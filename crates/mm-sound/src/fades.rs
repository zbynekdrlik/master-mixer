//! Faders on their way. The sound goes there by itself, evenly. But what it is told before
//! its first block counts at once, and a fade would be at its end; and while the card stands
//! still, so does the fade. So it gets a fade only while it is played, and until then where
//! the fader is just now.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mm_mix::Controls;
use mm_settings::{Change, What};

/// A fader that is told where it is gets there in so many ms of sound, and what is told is
/// taken after so many blocks.
const GLIDES_MS: u32 = 10;
const TAKEN: u64 = 2;
/// After so many looks without a block the card stands still. One or two are chance.
const STILL: u32 = 3;

pub(crate) struct Fades {
    all: BTreeMap<String, Going>,
    /// So many blocks after it was told where a fader is, it is there.
    glides: u64,
    /// How many blocks were played at the last look, and how many looks ago that was.
    blocks: u64,
    still: u32,
}

/// From one level to the other, in dB.
pub(crate) struct Fade {
    pub from: f64,
    pub to: f64,
    pub long: Duration,
    pub began: Instant,
}

#[derive(Clone, Copy)]
enum Told {
    Nothing,
    /// Where it was, when so many blocks had been played.
    Is(u64),
    Goes,
}

struct Going {
    fade: Fade,
    told: Told,
}

impl Fade {
    fn rest(&self, now: Instant) -> Duration {
        (self.long).saturating_sub(now.saturating_duration_since(self.began))
    }

    fn level(&self, now: Instant) -> f64 {
        let rest = self.rest(now).as_secs_f64() / self.long.as_secs_f64().max(f64::MIN_POSITIVE);
        self.to + (self.from - self.to) * rest
    }
}

impl Fades {
    pub fn new(rate: u32, block: usize) -> Self {
        let frames = u64::from(rate * GLIDES_MS / 1000);
        Self {
            all: BTreeMap::new(),
            glides: frames.div_ceil(block as u64) + TAKEN,
            blocks: 0,
            still: 0,
        }
    }

    /// The next look at it begins it. The one before of this strip is over.
    pub fn begin(&mut self, strip: String, fade: Fade) {
        let told = Told::Nothing;
        self.all.insert(strip, Going { fade, told });
    }

    /// Somebody else has the fader now.
    pub fn end(&mut self, strip: &str) {
        self.all.remove(strip);
    }

    /// Tells the sound what it has to know now. This is called again and again, a few
    /// blocks apart.
    pub fn look(&mut self, controls: &mut Controls, now: Instant) {
        let blocks = controls.graph.blocks();
        let is_still = std::mem::replace(&mut self.blocks, blocks) == blocks;
        self.still = if is_still { self.still + 1 } else { 0 };
        let (stands, glides) = (self.still >= STILL, self.glides);
        self.all.retain(|strip, Going { fade, told }| {
            let rest = fade.rest(now);
            let done = match *told {
                Told::Goes if !stands => Ok(()),
                Told::Is(at) if !stands && blocks >= at + glides => {
                    *told = Told::Goes;
                    // A shorter one would be a click. Without a time it is none.
                    let long = Duration::from_millis(GLIDES_MS.into())..;
                    let rest = Some(rest).filter(|rest| long.contains(rest));
                    controls.fade(strip, fade.to, rest.unwrap_or_default())
                }
                // It is on its way there, which every further word would begin anew.
                Told::Is(_) if !stands && !rest.is_zero() => Ok(()),
                _ => {
                    *told = Told::Is(blocks);
                    controls.change(&[Change {
                        strip: strip.clone(),
                        what: What::FaderDb(Some(fade.level(now))),
                    }])
                }
            };
            if let Err(error) = &done {
                tracing::error!(strip, %error, "a fader does not go there");
            }
            done.is_ok() && !rest.is_zero()
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test may fail this way")]
mod tests {
    use astack_graph::Place;

    use super::*;
    use crate::by_hand::{BLOCK, Played};

    const LOOK: Duration = Duration::from_millis(10);

    /// As many as there are in the 10 ms of this look: seven and a half.
    fn all(nth: u32) -> usize {
        7 + nth as usize % 2
    }

    /// Goes from one level to the other in 600 ms, and is looked at every 10 ms, in which
    /// so many blocks are played as `blocks` says. What comes back is how loud each look
    /// was, in dB, and NaN without a block.
    fn heard(from: f64, to: f64, blocks: impl Fn(u32) -> usize) -> Vec<f64> {
        let mut played = Played::new(1);
        let mut fades = Fades::new(96_000, BLOCK);
        let began = Instant::now();
        let long = Duration::from_millis(600);
        let fade = Fade {
            from,
            to,
            long,
            began,
        };
        fades.begin("s1".into(), fade);
        let strip = played.controls.strip("s1").unwrap();
        let looks = (0..70).map(|nth| {
            fades.look(&mut played.controls, began + LOOK * nth);
            let blocks = blocks(nth);
            played.pass(blocks);
            let level = played.controls.graph.level(strip.at(Place::AfterMute));
            match blocks {
                0 => f64::NAN,
                _ => 20.0 * (level[0] / 0.05).log10(),
            }
        });
        looks.collect()
    }

    /// From this look on it is where a fade of 60 dB is then, or was three looks before,
    /// as it takes so long until the sound has the rest of it.
    fn is_there(heard: &[f64], from: f64, to: f64, first: usize) {
        for (nth, heard) in heard.iter().enumerate().skip(first) {
            let share = ((nth + 1) as f64 / 60.0).min(1.0);
            let is = from + (to - from) * share;
            assert!((is - heard).abs() <= 4.0, "{heard} at {nth} and not {is}");
        }
    }

    #[test]
    fn a_fader_goes_evenly_while_it_is_played() {
        for (from, to) in [(-60.0, 0.0), (0.0, -60.0)] {
            is_there(&heard(from, to, all), from, to, 5);
        }
    }

    /// Whoever looks may be held up, whichever look was the last one.
    #[test]
    fn it_goes_on_while_nobody_looks() {
        for looks in 10..13 {
            let mut played = Played::new(1);
            let mut fades = Fades::new(96_000, BLOCK);
            let fade = Fade {
                from: 0.0,
                to: -60.0,
                long: LOOK * 60,
                began: Instant::now(),
            };
            let began = fade.began;
            fades.begin("s1".into(), fade);
            for nth in 0..looks {
                fades.look(&mut played.controls, began + LOOK * nth);
                played.pass(all(nth));
            }
            (0..30).for_each(|nth| played.pass(all(nth)));
            let strip = played.controls.strip("s1").unwrap().at(Place::AfterMute);
            // What was before does not count.
            let _ = played.controls.graph.level(strip);
            played.pass(1);
            let heard = 20.0 * (played.controls.graph.level(strip)[0] / 0.05).log10();
            let is = -f64::from(looks + 30);
            assert!(
                (is - heard).abs() < 4.0,
                "{heard} after {looks} and not {is}"
            );
        }
    }

    #[test]
    fn a_card_that_opens_later_hears_it_where_it_is_then() {
        for (from, to) in [(-60.0, 0.0), (0.0, -60.0)] {
            let heard = heard(from, to, |nth| if nth < 30 { 0 } else { all(nth) });
            assert!(heard[..30].iter().all(|level| level.is_nan()));
            is_there(&heard, from, to, 30);
        }
    }

    /// However many blocks there are until it is looked at again for the first time.
    #[test]
    fn a_card_that_stood_still_hears_it_where_it_is_then() {
        for (from, to) in [(-60.0, 0.0), (0.0, -60.0)] {
            for first in 0..=8 {
                let heard = heard(from, to, |nth| match nth {
                    10..40 => 0,
                    40 => first,
                    _ => all(nth),
                });
                is_there(&heard[..10], from, to, 5);
                is_there(&heard, from, to, 44);
            }
        }
    }

    /// However little of it is left when the sound gets it, and whenever it is looked at.
    #[test]
    fn no_fade_is_so_short_that_it_clicks() {
        for (ms, first) in (1..=35).flat_map(|ms| (0..10).map(move |first| (ms, first))) {
            let mut played = Played::new(1);
            // Before the fader and after the mute, of the one strip there is.
            let mut ears = played.listeners.take().unwrap().loudness.remove(1);
            let mut fades = Fades::new(96_000, BLOCK);
            let began = Instant::now();
            played.pass(8);
            let fade = Fade {
                from: 0.0,
                to: -60.0,
                long: Duration::from_millis(ms),
                began,
            };
            fades.begin("s1".into(), fade);
            let mut sound = vec![0.0; 2 * 96_000];
            let mut heard = 0;
            for nth in 0..8 {
                let at = began + Duration::from_millis(first) + LOOK * nth;
                fades.look(&mut played.controls, at);
                played.pass(all(nth));
                heard += ears.take(&mut sound[heard..]);
            }
            let left: Vec<f32> = sound[..heard].iter().step_by(2).copied().collect();
            let steps = left.windows(2).map(|two| (two[1] - two[0]).abs() / 0.05);
            let steepest = steps.fold(0.0, f32::max);
            assert!(steepest < 0.01, "{steepest} in {ms} ms, seen after {first}");
            let last = 20.0 * (left[left.len() - 1] / 0.05).log10();
            assert!((last + 60.0).abs() < 0.1, "{last} after {ms} ms");
        }
    }

    #[test]
    fn whoever_takes_the_fader_has_it() {
        // Before the sound has the rest of it, and behind that.
        for taken in [1, 5] {
            let mut played = Played::new(2);
            let mut fades = Fades::new(96_000, BLOCK);
            let began = Instant::now();
            for strip in ["s1", "s2", "nobody"] {
                let fade = Fade {
                    from: 0.0,
                    to: -40.0,
                    long: LOOK * 10,
                    began,
                };
                fades.begin(strip.into(), fade);
            }
            for nth in 0..20 {
                if nth == taken {
                    fades.end("s1");
                    let what = What::FaderDb(Some(6.0));
                    let strip = "s1".into();
                    played.controls.change(&[Change { strip, what }]).unwrap();
                }
                fades.look(&mut played.controls, began + LOOK * nth);
                played.pass(8);
            }
            let mut level = |strip: &str| {
                let strip = played.controls.strip(strip).unwrap();
                // What was before does not count.
                let _ = played.controls.graph.level(strip.at(Place::AfterMute));
                played.pass(8);
                played.controls.graph.level(strip.at(Place::AfterMute))[0]
            };
            assert!((level("s1") - 0.05 * 1.995).abs() < 1e-3);
            assert!((level("s2") - 0.1 * 0.01).abs() < 1e-5);
            assert!(fades.all.is_empty());
        }
    }
}
