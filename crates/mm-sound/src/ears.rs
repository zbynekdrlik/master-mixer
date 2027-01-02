//! Listening beside the thread of the sound: how loud each strip is, and the sound of
//! the places that somebody wants to hear.

use std::time::{Duration, Instant, SystemTime};

use astack_graph::Ears;
use astack_loudness::LoudnessWindow;
use mm_mix::{Controls, Listeners};
use mm_site::Tap;

use crate::wire::{FromSound, Heard, Loud, Wanted};

/// How often loudness is told. Surfaces get it 5 times a second.
const TELLS: Duration = Duration::from_millis(200);
/// Over so many seconds it is measured.
const LOUD: u64 = 3;
/// When nothing comes for longer than this, the card stands still. A block takes a few
/// milliseconds at most.
const STANDS: Duration = Duration::from_millis(20);
/// When everything comes later than it should by more than [`STANDS`] for so long, it is
/// not whoever takes it that is late: the card left out some sound here and there.
const LEFT_OUT: Duration = Duration::from_millis(500);
/// The clock of the card and that of the computer do not go alike. One part in so many
/// is more than they ever differ.
const DIFFER: u32 = 1000;

pub(crate) struct Listening {
    rate: u32,
    loudness: Vec<Window>,
    /// How many frames were measured until loudness was told.
    told: u64,
    sounds: Vec<Sound>,
    /// As much as waits at most.
    room: Vec<f32>,
    tells: Instant,
}

/// Measures how loud a place is.
struct Window {
    ears: Ears,
    window: LoudnessWindow,
    /// How many frames it has measured.
    frames: u64,
}

struct Sound {
    at: Tap,
    ears: Ears,
    /// None when nobody wants to hear it.
    count: Option<Count>,
}

/// One moment, by two clocks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    pub steady: Instant,
    /// Since 1970. Somebody may set this one.
    pub since_1970: Duration,
}

impl Now {
    pub fn look() -> Self {
        let look = || {
            let steady = Instant::now();
            let since_1970 = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
            (steady.elapsed(), steady, since_1970)
        };
        // Whoever was held up in between has two moments and not one. That is hardly so
        // twice, and the look that took less time counts.
        let (_, steady, since_1970) = look().min(look());
        Self { steady, since_1970 }
    }
}

/// The frames of a place since it is listened to.
#[derive(Debug, Default)]
struct Count {
    wish: u64,
    /// Those that did not come count too: a number always says when it was.
    frames: u64,
    /// For how many there was no room by then, ever.
    lost: u64,
    /// When the first one was.
    began: Option<Instant>,
    /// Since when nothing comes, and since when everything comes late.
    still: Option<Instant>,
    late: Option<Instant>,
}

impl Listening {
    pub fn new(listeners: Listeners, rate: u32) -> Self {
        let loudness = listeners.loudness.into_iter().map(|ears| Window {
            ears,
            window: LoudnessWindow::new(rate),
            frames: 0,
        });
        let sounds = (listeners.sounds.into_iter()).map(|(at, ears)| Sound {
            at,
            ears,
            count: None,
        });
        Self {
            rate,
            loudness: loudness.collect(),
            told: 0,
            sounds: sounds.collect(),
            room: vec![0.0; rate as usize],
            tells: Instant::now(),
        }
    }

    /// Listens to these places and to no other. One that is heard already goes on
    /// without a hole, and begins anew when its wish has another number.
    pub fn want(&mut self, controls: &mut Controls, wanted: &[Wanted]) {
        for Wanted { at, .. } in wanted {
            if self.sounds.iter().all(|sound| sound.at != *at) {
                tracing::error!(%at, "there is nothing to hear");
            }
        }
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let wanted = wanted.iter().find(|wanted| wanted.at == sound.at);
            let wish = wanted.map(|wanted| wanted.wish);
            if wish == sound.count.as_ref().map(|count| count.wish) {
                continue;
            }
            // What waits is from before.
            sound.ears.take(&mut self.room);
            if let Err(error) = controls.listen(nth, wish.is_some()) {
                tracing::error!(%error, "a listener does not take that");
                continue;
            }
            sound.count = wish.map(|wish| Count {
                wish,
                lost: controls.unheard(nth),
                ..Count::default()
            });
        }
    }

    /// Takes what came since the last time, and says what there is to tell of it.
    pub fn take(&mut self, controls: &Controls, mut now: impl FnMut() -> Now) -> Vec<FromSound> {
        let mut told = Vec::new();
        for place in &mut self.loudness {
            let samples = place.ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            let side = |nth| -> Vec<f32> { samples.iter().skip(nth).step_by(2).copied().collect() };
            let left = side(0);
            place.window.feed(&left, &side(1));
            place.frames += left.len() as u64;
        }
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let samples = sound.ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            if let Some(count) = &mut sound.count {
                let unheard = controls.unheard(nth);
                let wish = count.wish;
                // Not sooner: what came meanwhile would seem to come early.
                let numbered = count.next(samples.len() as u64 / 2, self.rate, unheard, now());
                told.extend(numbered.map(|(first, began)| {
                    FromSound::Heard(Heard {
                        at: sound.at.clone(),
                        wish,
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
        let measured = self.loudness.iter().map(|place| place.frames);
        let measured = measured.min().unwrap_or_default();
        let before = std::mem::replace(&mut self.told, measured);
        let is_known = measured > before && measured >= LOUD * u64::from(self.rate);
        is_known.then(|| {
            let loud = self.loudness.iter().map(|place| Loud {
                short: place.window.short_term().map(|loud| loud as f32),
                voice: place.window.voice().map(|loud| loud as f32),
            });
            loud.collect()
        })
    }
}

impl Count {
    /// The number of the first of so many frames that came until now, and when the
    /// frame with the number 0 was, since 1970. `unheard` is how many frames this listener had no
    /// room for, ever.
    fn next(&mut self, many: u64, rate: u32, unheard: u64, now: Now) -> Option<(u64, Duration)> {
        let Now {
            steady: now,
            since_1970,
        } = now;
        if many == 0 {
            self.still.get_or_insert(now);
            return None;
        }
        let long = |frames: u64| Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let past = |since| now.saturating_duration_since(since);
        let stood = (self.still.take()).is_some_and(|since| past(since) > STANDS);
        // Lost is what came when all this was waiting already.
        let came = many + (unheard - self.lost);
        self.lost = unheard;
        // Whatever comes late only makes this later.
        let seen = now.checked_sub(long(self.frames + came))?;
        let began = self.began.unwrap_or(seen);
        let late = seen.saturating_duration_since(began);
        if late <= STANDS {
            self.late = None;
        }
        if late > STANDS && (stood || past(*self.late.get_or_insert(now)) > LEFT_OUT) {
            self.frames += (late.as_secs_f64() * f64::from(rate)) as u64;
            self.late = None;
            self.began = Some(began);
        } else {
            let most = began + long(came) / DIFFER;
            self.began = Some(seen.min(most));
        }
        let first = self.frames;
        self.frames += came;
        // Whoever sets the clock of the computer moves this, and no number.
        let ago = now.saturating_duration_since(self.began?);
        Some((first, since_1970.saturating_sub(ago)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::LazyLock;

    use super::*;
    use crate::by_hand::{self, BLOCK, STEP};

    /// Hears so many strips.
    const STRIPS: usize = 12;

    /// The mixer, played by hand.
    struct Played {
        by_hand: by_hand::Played,
        listening: Listening,
        /// The strips that are heard, each with the number of its wish.
        wanted: BTreeMap<usize, u64>,
        wish: u64,
        /// How long no sound was played.
        stood: Duration,
    }

    impl Played {
        fn new() -> Self {
            let mut by_hand = by_hand::Played::new(STRIPS);
            let listeners = by_hand.listeners.take().unwrap();
            Self {
                by_hand,
                listening: Listening::new(listeners, 96_000),
                wanted: BTreeMap::new(),
                wish: 0,
                stood: Duration::ZERO,
            }
        }

        /// Those that are heard already keep their numbers.
        fn want(&mut self, strips: impl IntoIterator<Item = usize>) {
            self.wish += 1;
            let wish = |nth| (nth, *self.wanted.get(&nth).unwrap_or(&self.wish));
            self.wanted = strips.into_iter().map(wish).collect();
            let wanted = self.wanted.iter().map(|(nth, wish)| Wanted {
                at: format!("s{nth}@in").parse().unwrap(),
                wish: *wish,
            });
            let wanted: Vec<_> = wanted.collect();
            self.listening.want(&mut self.by_hand.controls, &wanted);
        }

        /// Plays so many blocks and takes what was heard only then.
        fn play(&mut self, blocks: usize) -> Vec<Heard> {
            self.pass(blocks);
            let told = self.take().into_iter();
            let heard = told.filter_map(|word| match word {
                FromSound::Heard(heard) => Some(heard),
                _ => None,
            });
            heard.collect()
        }

        /// At the moment in which the last block was played.
        fn take(&mut self) -> Vec<FromSound> {
            self.take_and_play(0)
        }

        /// So many blocks are played right after somebody has looked at the clock.
        fn take_and_play(&mut self, mut blocks: usize) -> Vec<FromSound> {
            let by_hand::Played {
                sound,
                controls,
                start,
                ..
            } = &mut self.by_hand;
            let now = || {
                let played = Duration::from_secs_f64(*start as f64 / 96_000.0);
                let now = at(played + self.stood);
                by_hand::play(sound, controls, start, std::mem::take(&mut blocks));
                now
            };
            self.listening.take(controls, now)
        }

        /// Plays so many blocks, and nobody takes what was heard.
        fn pass(&mut self, blocks: usize) {
            self.by_hand.pass(blocks);
        }
    }

    /// So long after both clocks began.
    fn at(since: Duration) -> Now {
        static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
        Now {
            steady: *BEGAN + since,
            since_1970: since,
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
        for _ in 0..10 {
            played.stood += Duration::from_millis(10);
            assert_eq!(played.play(0), []);
        }
        let after = played.play(1).remove(0);
        assert!(after.first.abs_diff(128 + 9600) <= 1, "{}", after.first);
        assert_eq!(before.began_us, after.began_us);
    }

    #[test]
    fn a_count_begins_with_what_comes_from_then_on() {
        let mut played = Played::new();
        played.want(1..=1);
        // Nobody took it, and the two words come together.
        played.pass(100);
        played.want([]);
        played.pass(1);
        played.want(1..=1);
        let heard = played.play(20).remove(0);
        assert_eq!((heard.wish, heard.first), (3, 0));
        assert_eq!(heard.samples.len(), 2 * 20 * BLOCK);
    }

    #[test]
    fn another_number_begins_a_count_without_an_end_before() {
        let mut played = Played::new();
        played.want(1..=2);
        played.play(1);
        played.pass(5);
        // Somebody begins anew with the first, and the second goes on.
        played.wanted.remove(&1);
        played.want(1..=2);
        let heard = played.play(1);
        let told: Vec<_> = (heard.iter())
            .map(|heard| (heard.wish, heard.first, heard.samples.len() / 2 / BLOCK))
            .collect();
        assert_eq!(told, [(2, 0, 1), (1, 128, 6)]);
    }

    #[test]
    fn whoever_wants_what_is_not_there_is_told() {
        let mut played = Played::new();
        for (place, wanted) in [("s1@after-mute", 0), ("nobody@after-mute", 1)] {
            let at = place.parse().unwrap();
            let places = [Wanted { at, wish: 1 }];
            let Played {
                by_hand, listening, ..
            } = &mut played;
            let told = by_hand::errors(|| listening.want(&mut by_hand.controls, &places));
            assert_eq!(told, wanted, "{place}");
        }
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
        // Whoever comes back begins anew, and what was lost before does not count.
        played.want([]);
        (0..10).for_each(|_| assert_eq!(played.play(1), []));
        played.want(1..=1);
        let again = (0..2).map(|_| played.play(1).remove(0));
        let again: Vec<_> = again.map(|heard| (heard.wish, heard.first)).collect();
        assert_eq!((third.wish, again), (1, vec![(3, 0), (3, 128)]));
    }

    #[test]
    fn frames_have_numbers_and_the_first_one_a_moment() {
        let mut count = Count {
            lost: 5,
            ..Count::default()
        };
        let ms = Duration::from_millis;
        let mut next = |many, unheard, now| count.next(many, 1000, unheard, at(ms(now)));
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
    fn what_a_card_left_out_here_and_there_is_found_too() {
        let mut count = Count::default();
        let ms = Duration::from_millis;
        // From the third second on 30 ms are missing, and nobody saw it stand.
        let numbers = (1..=400u64).map(|nth| {
            let missing = if nth > 200 { 30 } else { 0 };
            count.next(10, 1000, 0, at(ms(nth * 10 + missing))).unwrap()
        });
        let numbers: Vec<_> = numbers.map(|(first, _)| first).collect();
        let holes = numbers.windows(2).enumerate();
        let holes = holes.filter(|(_, pair)| pair[1] != pair[0] + 10);
        let holes: Vec<_> = holes.map(|(nth, pair)| (nth, pair[1] - pair[0])).collect();
        assert!(
            matches!(holes[..], [(250..=252, 38..=40)]),
            "half a second later: {holes:?}"
        );
    }

    #[test]
    fn what_comes_while_it_looks_at_the_clock_is_no_hole() {
        let mut played = Played::new();
        played.want(1..=1);
        (0..100).for_each(|_| drop(played.play(1)));
        // 50 ms, as long as a computer that has much to do may hold it up.
        let held_up = played.take_and_play(38);
        assert!(
            !held_up
                .iter()
                .any(|word| matches!(word, FromSound::Heard(_)))
        );
        let heard: Vec<Heard> = (0..1000).flat_map(|_| played.play(1)).collect();
        let mut next = 100 * BLOCK as u64;
        for heard in heard {
            assert_eq!(heard.first, next);
            next += heard.samples.len() as u64 / 2;
            assert!(heard.began_us < 100, "{} at {next}", heard.began_us);
        }
    }

    #[test]
    fn whoever_sets_the_clock_moves_the_moment_and_makes_no_hole() {
        let ms = Duration::from_millis;
        for (before, after) in [(1000, 2000), (1000, 1100), (1000, 1015), (2000, 1000)] {
            let mut count = Count::default();
            let mut next = |nth: u64, clock| {
                let now = Now {
                    since_1970: ms(clock + nth * 10),
                    ..at(ms(nth * 10))
                };
                count.next(10, 1000, 0, now).unwrap()
            };
            for nth in 1..=100 {
                assert_eq!(next(nth, before), ((nth - 1) * 10, ms(before)));
            }
            for nth in 101..=300 {
                assert_eq!(next(nth, after), ((nth - 1) * 10, ms(after)));
            }
        }
    }

    /// Ten frames in 10 ms each, after two that came in time. Says the numbers of those
    /// that come then, at so many µs, and nothing comes where there is a no.
    fn numbers(then: &[(u64, bool)]) -> Vec<u64> {
        let mut count = Count::default();
        let in_time = [(10_000, true), (20_000, true)];
        let all = in_time.iter().chain(then).filter_map(|&(us, comes)| {
            let now = at(Duration::from_micros(us));
            let many = if comes { 10 } else { 0 };
            Some(count.next(many, 1000, 0, now)?.0)
        });
        all.skip(2).collect()
    }

    #[test]
    fn a_hole_is_only_what_is_longer_than_it_may_be() {
        // Nothing for 20 ms, and it comes 25 ms late. Nothing for longer than that.
        assert_eq!(numbers(&[(35_000, false), (55_000, true)]), [20]);
        assert_eq!(numbers(&[(34_999, false), (55_000, true)]), [45]);
        // Nothing for 21 ms, and it comes 20 ms late. And later than that.
        assert_eq!(numbers(&[(29_000, false), (50_000, true)]), [20]);
        assert_eq!(numbers(&[(29_000, false), (51_000, true)]), [41]);
        // Late, once only by 20 ms, where the beginning is 10 µs later by then, and after
        // that for 500 ms and for longer.
        let late = (75_000..=585_000).step_by(10_000).map(|us| (us, true));
        let all: Vec<_> = [(55_000, true), (60_010, true)]
            .into_iter()
            .chain(late)
            .collect();
        let numbers = numbers(&all);
        let (last, before) = numbers.split_last().unwrap();
        assert!(before.iter().copied().eq((20..).step_by(10).take(53)));
        // 25 ms without the 10 µs that the beginning is later with each of them.
        assert_eq!(*last, 20 + 530 + 24);
    }

    #[test]
    fn the_moment_goes_with_the_clock_of_the_computer() {
        let mut count = Count::default();
        // The card is 200 ppm slower: after an hour it is 720 ms.
        let moments = (1..=360_000u64).map(|nth| {
            let now = Duration::from_micros(nth * 10_002);
            let (first, began) = count.next(960, 96_000, 0, at(now)).unwrap();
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
                drop(played.take());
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
