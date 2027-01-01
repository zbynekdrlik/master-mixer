//! Faders on their way. The sound goes there by itself, evenly. But what it is told before
//! its first block counts at once, and a fade would be at its end; and while the card stands
//! still, so does the fade. So it gets a fade only while it is played, and until then where
//! the fader is just now.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mm_mix::Controls;
use mm_settings::{Change, What};

/// So many blocks after it was told where a fader is, the sound has taken that.
const TAKEN: u64 = 2;
/// After so many looks without a block the card stands still. One or two are chance.
const STILL: u32 = 3;

#[derive(Default)]
pub(crate) struct Fades {
    all: BTreeMap<String, Going>,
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
        let stands = self.still >= STILL;
        self.all.retain(|strip, Going { fade, told }| {
            let rest = fade.rest(now);
            let done = match *told {
                Told::Goes if !stands => Ok(()),
                Told::Is(at) if blocks >= at + TAKEN => {
                    *told = Told::Goes;
                    controls.fade(strip, fade.to, rest)
                }
                before => {
                    *told = match before {
                        Told::Is(_) => before,
                        _ => Told::Is(blocks),
                    };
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
    use crate::by_hand::Played;

    const LOOK: Duration = Duration::from_millis(10);

    /// As many as there are in the 10 ms of this look: seven and a half.
    fn all(nth: u32) -> usize {
        7 + nth as usize % 2
    }

    /// Goes from -60 dB to 0 in 600 ms, and is looked at every 10 ms, in which so many
    /// blocks are played as `blocks` says. What comes back is how loud each look was, in
    /// dB, and NaN without a block.
    fn heard(blocks: impl Fn(u32) -> usize) -> Vec<f64> {
        let mut played = Played::new(1);
        let mut fades = Fades::default();
        let began = Instant::now();
        let fade = Fade {
            from: -60.0,
            to: 0.0,
            long: Duration::from_millis(600),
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

    /// Where it is at most, at the end of a look, and how much lower it may be.
    fn is_there(heard: &[f64], from: usize) {
        for (nth, heard) in heard.iter().enumerate().skip(from) {
            let most = (-60.0 + (nth + 1) as f64).min(0.0);
            assert!(
                (most - 3.0..most + 0.5).contains(heard),
                "{heard} at {nth} and not {most}"
            );
        }
    }

    #[test]
    fn a_fader_goes_evenly_while_it_is_played() {
        is_there(&heard(all), 2);
    }

    #[test]
    fn a_card_that_opens_later_hears_it_where_it_is_then() {
        let heard = heard(|nth| if nth < 30 { 0 } else { all(nth) });
        assert!(heard[..30].iter().all(|level| level.is_nan()));
        is_there(&heard, 30);
    }

    #[test]
    fn a_card_that_stood_still_hears_it_where_it_is_then() {
        let heard = heard(|nth| if (10..40).contains(&nth) { 0 } else { all(nth) });
        is_there(&heard[..10], 2);
        is_there(&heard, 42);
    }

    #[test]
    fn whoever_takes_the_fader_has_it() {
        let mut played = Played::new(2);
        let mut fades = Fades::default();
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
            if nth == 5 {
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
