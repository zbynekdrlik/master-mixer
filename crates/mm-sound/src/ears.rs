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
/// Over so many seconds it is measured.
const LOUD: u64 = 3;
/// When nothing comes for longer than this, the card stands still. A block takes a few
/// milliseconds at most.
const STANDS: Duration = Duration::from_millis(20);
/// The clock of the card and that of the computer do not go alike. One part in so many
/// is more than they ever differ.
const DIFFER: u32 = 1000;

pub(crate) struct Listening {
    rate: u32,
    loudness: Vec<(Ears, LoudnessWindow)>,
    /// How many frames were played since the start, and until loudness was told.
    played: u64,
    told: u64,
    sounds: Vec<Sound>,
    /// As much as waits at most.
    room: Vec<f32>,
    tells: Instant,
}

struct Sound {
    at: Tap,
    ears: Ears,
    /// None when nobody wants to hear it.
    count: Option<Count>,
}

/// The frames of a place since it is listened to.
#[derive(Debug, Default)]
struct Count {
    /// Those that did not come count too: a number always says when it was.
    frames: u64,
    /// For how many there was no room by then, ever.
    lost: u64,
    /// When the first one was, since 1970.
    began: Option<Duration>,
    /// Since when nothing comes.
    still: Option<Duration>,
}

impl Listening {
    pub fn new(listeners: Listeners, rate: u32) -> Self {
        let loudness = listeners.loudness.into_iter();
        let sounds = (listeners.sounds.into_iter()).map(|(at, ears)| Sound {
            at,
            ears,
            count: None,
        });
        Self {
            rate,
            loudness: loudness
                .map(|ears| (ears, LoudnessWindow::new(rate)))
                .collect(),
            played: 0,
            told: 0,
            sounds: sounds.collect(),
            room: vec![0.0; rate as usize],
            tells: Instant::now(),
        }
    }

    /// Listens to these places and to no other. One that is heard already goes on
    /// without a hole.
    pub fn want(&mut self, controls: &mut Controls, wanted: &[Tap]) {
        for tap in wanted {
            if self.sounds.iter().all(|sound| sound.at != *tap) {
                tracing::error!(%tap, "there is nothing to hear");
            }
        }
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let is_wanted = wanted.contains(&sound.at);
            if is_wanted == sound.count.is_some() {
                continue;
            }
            if let Err(error) = controls.listen(nth, is_wanted) {
                tracing::error!(%error, "a listener does not take that");
                continue;
            }
            sound.count = is_wanted.then(|| Count {
                lost: controls.unheard(nth),
                ..Count::default()
            });
        }
    }

    /// Takes what came since the last time, and says what there is to tell of it.
    pub fn take(&mut self, controls: &Controls) -> Vec<FromSound> {
        let mut told = Vec::new();
        let mut played = 0;
        for (ears, window) in &mut self.loudness {
            let samples = ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            let side = |nth| -> Vec<f32> { samples.iter().skip(nth).step_by(2).copied().collect() };
            let left = side(0);
            window.feed(&left, &side(1));
            played = left.len() as u64;
        }
        self.played += played;
        let now = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let samples = sound.ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            if let Some(count) = &mut sound.count {
                let unheard = controls.unheard(nth);
                let numbered = count.next(samples.len() as u64 / 2, self.rate, unheard, now);
                told.extend(numbered.map(|(first, began)| {
                    FromSound::Heard(Heard {
                        at: sound.at.clone(),
                        first,
                        began_us: began.as_micros() as u64,
                        samples: samples.to_vec(),
                    })
                }));
            }
        }
        let now = Instant::now();
        if self.tells.saturating_duration_since(now).is_zero() {
            self.tells = now + TELLS;
            told.push(FromSound::Loud(self.loud()));
        }
        told
    }

    /// How loud it is now. Nobody knows while nothing is played, nor in the beginning.
    fn loud(&mut self) -> Option<Vec<Loud>> {
        let before = std::mem::replace(&mut self.told, self.played);
        let is_known = self.played > before && self.played >= LOUD * u64::from(self.rate);
        is_known.then(|| {
            let loud = self.loudness.iter().map(|(_, window)| Loud {
                short: window.short_term().map(|loud| loud as f32),
                voice: window.voice().map(|loud| loud as f32),
            });
            loud.collect()
        })
    }
}

impl Count {
    /// The number of the first of so many frames that came until now, and when the
    /// frame with the number 0 was. `unheard` is how many frames this listener had no
    /// room for, ever.
    fn next(
        &mut self,
        many: u64,
        rate: u32,
        unheard: u64,
        now: Duration,
    ) -> Option<(u64, Duration)> {
        if many == 0 {
            self.still.get_or_insert(now);
            return None;
        }
        let long = |frames: u64| Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let still = self.still.take();
        let stands = still.is_some_and(|since| now.saturating_sub(since) > STANDS);
        // Lost is what came when all this was waiting already.
        let came = many + (unheard - self.lost);
        self.lost = unheard;
        // Whatever comes late only makes this later.
        let seen = now.checked_sub(long(self.frames + came))?;
        let began = self.began.unwrap_or(seen);
        let late = seen.saturating_sub(began);
        if stands && late > STANDS {
            self.frames += (late.as_secs_f64() * f64::from(rate)) as u64;
            self.began = Some(began);
        } else {
            let most = began + long(came) / DIFFER;
            self.began = Some(seen.min(most));
        }
        let first = self.frames;
        self.frames += came;
        Some((first, self.began?))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use mm_mix::{Mixer, Plan};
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
            let taps: Vec<Tap> = taps.collect();
            self.listening.want(&mut self.controls, &taps);
        }

        /// Plays so many blocks and takes what was heard only then.
        fn play(&mut self, blocks: usize) -> Vec<Heard> {
            self.pass(blocks);
            let told = self.listening.take(&self.controls).into_iter();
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
        played.want(1..=8);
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
        let mut next = |many, unheard, now| count.next(many, 1000, unheard, ms(now));
        assert_eq!(next(10, 5, 2010), Some((0, ms(2000))));
        // Late by 7 ms, which says next to nothing of when it was.
        let late = Some((10, ms(2000) + Duration::from_micros(10)));
        assert_eq!(next(10, 5, 2027), late);
        // Earlier than thought: the first was late as well.
        assert_eq!(next(10, 5, 2028), Some((20, ms(1998))));
        // Four were lost behind it.
        assert_eq!(next(10, 9, 2042), Some((30, ms(1998))));
        assert_eq!(next(10, 9, 2052), Some((44, ms(1998))));
        // Nothing comes for a moment, and then it was only late.
        assert_eq!(next(0, 9, 2053), None);
        assert_eq!(next(30, 9, 2082), Some((54, ms(1998))));
        // It stands for 100 ms, and what comes then is as much later.
        assert_eq!(next(0, 9, 2083), None);
        assert_eq!(next(0, 9, 2150), None);
        assert_eq!(next(10, 9, 2192), Some((184, ms(1998))));
        assert_eq!(next(10, 9, 2202), Some((194, ms(1998))));
    }

    #[test]
    fn the_moment_goes_with_the_clock_of_the_computer() {
        let mut count = Count::default();
        // The card is 200 ppm slower: after an hour it is 720 ms.
        let moments = (1..=360_000u64).map(|nth| {
            let now = Duration::from_micros(nth * 10_002);
            let (first, began) = count.next(960, 96_000, 0, now).unwrap();
            let end = began + Duration::from_secs_f64((first + 960) as f64 / 96_000.0);
            now.abs_diff(end)
        });
        let most = moments.max().unwrap();
        assert!(most < Duration::from_millis(1), "{most:?}");
    }

    #[test]
    fn nobody_knows_how_loud_it_is_at_first_and_while_nothing_is_played() {
        let mut played = Played::new();
        // Only when it is asked for here.
        played.listening.tells += Duration::from_secs(3600);
        let blocks = |ms: usize| ms * 96 / BLOCK;
        // It waits for somebody for 200 ms at most.
        let mut pass = |ms| {
            for _ in 0..ms / 100 {
                played.pass(blocks(100));
                drop(played.listening.take(&played.controls));
            }
            played.listening.loud()
        };
        assert_eq!(pass(2900), None);
        // A sound that stays where it is, as here, is silence, and that is known.
        let silence = Loud::default();
        assert_eq!(pass(200), Some(vec![silence; 2 * STRIPS]));
        assert_eq!(pass(0), None);
        assert!(pass(100).is_some());
    }
}
