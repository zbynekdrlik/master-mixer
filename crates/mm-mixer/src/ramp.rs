//! Faders on their way to a level. The sound goes there by itself, evenly; here is where
//! they are meanwhile, for surfaces and for the settings.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mm_settings::FADER_DB;
use wstack_mixer::Level;

/// How often it is looked where they are.
pub const STEP: Duration = Duration::from_millis(10);
/// How many of them surfaces hear of: one in so many.
const TOLD: u32 = 4;

/// It counts for silence.
const LOWEST: f64 = *FADER_DB.start();

fn db(level: Level) -> f64 {
    match level {
        Level::Db(db) => db,
        Level::Down => LOWEST,
    }
}

struct Ramp {
    from: Level,
    to: Level,
    ms: u32,
    by: String,
    began: Instant,
    steps: u32,
    told: Told,
}

/// What the sound knows of it.
#[derive(Clone, Copy, PartialEq)]
enum Told {
    Nothing,
    /// Where it begins. What comes next may not be told in the same moment: of two levels
    /// at once only the last one counts.
    Begins,
    Goes,
}

/// Those that go just now, by the strip.
#[derive(Default)]
pub struct Ramps {
    all: BTreeMap<String, Ramp>,
    next: Option<Instant>,
}

/// Where a fader is now.
#[derive(Clone, Debug, PartialEq)]
pub struct At {
    pub strip: String,
    pub level: Level,
    pub by: String,
    /// Surfaces hear of this one.
    pub is_told: bool,
    pub is_end: bool,
    /// What the sound has to do for it.
    pub sound: Option<ForSound>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ForSound {
    /// The fader is there.
    Is(Level),
    /// It goes to this level, in dB, in so many milliseconds.
    Goes(f64, u32),
}

impl Ramps {
    pub fn begin(&mut self, strip: &str, from: Level, to: Level, ms: u32, by: &str, now: Instant) {
        let ramp = Ramp {
            from,
            to,
            ms,
            by: by.to_owned(),
            began: now,
            steps: 0,
            told: Told::Nothing,
        };
        self.all.insert(strip.to_owned(), ramp);
        self.next = Some(now);
    }

    /// Somebody else has the fader now.
    pub fn end(&mut self, strip: &str) {
        self.all.remove(strip);
    }

    /// There is another sound, and it knows nothing of them.
    pub fn untold(&mut self) {
        for ramp in self.all.values_mut() {
            ramp.told = Told::Nothing;
        }
    }

    /// When there is something to do for them again.
    pub fn due(&self) -> Option<Instant> {
        self.next.filter(|_| !self.all.is_empty())
    }

    /// Where they all are, when it is time for it.
    pub fn step(&mut self, now: Instant) -> Vec<At> {
        if self.due().is_none_or(|due| now < due) {
            return Vec::new();
        }
        self.next = Some(now + STEP);
        let all = self.all.iter_mut().map(|(strip, ramp)| {
            let (passed, ms) = (
                (now - ramp.began).as_secs_f64() * 1000.0,
                f64::from(ramp.ms),
            );
            let is_end = passed >= ms;
            let level = (ramp.to).on_the_way(ramp.from, LOWEST, passed, ms);
            // Silence is no place in between, neither at its begin nor at its end.
            let (sound, told) = match ramp.told {
                _ if is_end => (Some(ForSound::Is(ramp.to)), Told::Goes),
                Told::Nothing => (Some(ForSound::Is(Level::Db(db(level)))), Told::Begins),
                Told::Begins => {
                    let rest = (ms - passed).ceil() as u32;
                    (Some(ForSound::Goes(db(ramp.to), rest)), Told::Goes)
                }
                Told::Goes => (None, Told::Goes),
            };
            ramp.told = told;
            let at = At {
                strip: strip.clone(),
                level,
                by: ramp.by.clone(),
                is_told: is_end || ramp.steps.is_multiple_of(TOLD),
                is_end,
                sound,
            };
            ramp.steps += 1;
            at
        });
        let all: Vec<At> = all.collect();
        for at in all.iter().filter(|at| at.is_end) {
            self.all.remove(&at.strip);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(strip: &str, db: f64, is_told: bool, sound: Option<ForSound>) -> At {
        At {
            strip: strip.into(),
            level: Level::Db(db),
            by: "scene".into(),
            is_told,
            is_end: false,
            sound,
        }
    }

    fn is(db: f64) -> Option<ForSound> {
        Some(ForSound::Is(Level::Db(db)))
    }

    fn goes(db: f64, ms: u32) -> Option<ForSound> {
        Some(ForSound::Goes(db, ms))
    }

    #[test]
    fn it_goes_straight_in_db_and_ends_where_it_should() {
        let began = Instant::now();
        let after = |ms| began + Duration::from_millis(ms);
        let mut ramps = Ramps::default();
        assert_eq!(ramps.due(), None);
        ramps.begin("a", Level::Db(0.0), Level::Db(-10.0), 50, "scene", began);
        assert_eq!(ramps.due(), Some(began));
        assert_eq!(ramps.step(began), [at("a", 0.0, true, is(0.0))]);
        assert_eq!(ramps.due(), Some(began + STEP));
        assert_eq!(ramps.step(after(9)), []);
        for (ms, db, is_told, sound) in [
            (10, -2.0, false, goes(-10.0, 40)),
            (20, -4.0, false, None),
            (30, -6.0, false, None),
            (40, -8.0, true, None),
        ] {
            assert_eq!(ramps.step(after(ms)), [at("a", db, is_told, sound)]);
        }
        let end = At {
            is_end: true,
            ..at("a", -10.0, true, is(-10.0))
        };
        assert_eq!(ramps.step(after(50)), [end]);
        assert_eq!((ramps.due(), ramps.step(after(60))), (None, vec![]));
    }

    #[test]
    fn several_go_beside_each_other_and_one_can_be_taken_out() {
        let began = Instant::now();
        let mut ramps = Ramps::default();
        ramps.begin("a", Level::Db(0.0), Level::Db(-10.0), 100, "scene", began);
        ramps.begin("b", Level::Down, Level::Db(0.0), 70, "scene", began);
        let now = began + STEP;
        assert_eq!(
            ramps.step(now),
            [
                at("a", -1.0, true, is(-1.0)),
                at("b", -60.0, true, is(-60.0))
            ]
        );
        ramps.end("a");
        let goes = goes(0.0, 50);
        assert_eq!(ramps.step(now + STEP), [at("b", -50.0, false, goes)]);
        ramps.end("b");
        assert_eq!(ramps.due(), None);
    }

    #[test]
    fn from_silence_and_to_it_goes_through_the_lowest_level_and_a_new_sound_hears_of_it() {
        let began = Instant::now();
        let mut ramps = Ramps::default();
        ramps.begin("a", Level::Db(0.0), Level::Down, 70, "scene", began);
        ramps.begin("b", Level::Down, Level::Db(0.0), 70, "scene", began);
        let mut sound = |ms, is_new: bool| {
            if is_new {
                ramps.untold();
            }
            let all = ramps.step(began + Duration::from_millis(ms));
            all.into_iter().map(|at| at.sound).collect::<Vec<_>>()
        };
        assert_eq!(sound(0, false), [is(0.0), is(-70.0)]);
        assert_eq!(sound(10, false), [goes(-70.0, 60), goes(0.0, 60)]);
        assert_eq!(sound(20, false), [None, None]);
        assert_eq!(sound(30, true), [is(-30.0), is(-40.0)]);
        assert_eq!(sound(40, false), [goes(-70.0, 30), goes(0.0, 30)]);
        let down = Some(ForSound::Is(Level::Down));
        assert_eq!(sound(70, false), [down, is(0.0)]);
    }
}
