//! Faders on their way to a level.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mm_settings::FADER_DB;
use wstack_mixer::Level;

/// How often the sound gets a new level. It glides from one to the next in as much.
pub const STEP: Duration = Duration::from_millis(10);
/// How many of them surfaces hear of: one in so many.
const TOLD: u32 = 4;

struct Ramp {
    from: Level,
    to: Level,
    ms: u32,
    by: String,
    began: Instant,
    steps: u32,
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
        };
        self.all.insert(strip.to_owned(), ramp);
        self.next = Some(now);
    }

    /// Somebody else has the fader now.
    pub fn end(&mut self, strip: &str) {
        self.all.remove(strip);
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
            let passed = (now - ramp.began).as_secs_f64() * 1000.0;
            let is_end = passed >= f64::from(ramp.ms);
            let lowest = *FADER_DB.start();
            let at = At {
                strip: strip.clone(),
                level: (ramp.to).on_the_way(ramp.from, lowest, passed, f64::from(ramp.ms)),
                by: ramp.by.clone(),
                is_told: is_end || ramp.steps.is_multiple_of(TOLD),
                is_end,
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

    fn at(strip: &str, db: f64, is_told: bool, is_end: bool) -> At {
        At {
            strip: strip.into(),
            level: Level::Db(db),
            by: "scene".into(),
            is_told,
            is_end,
        }
    }

    #[test]
    fn it_goes_straight_in_db_and_ends_where_it_should() {
        let began = Instant::now();
        let after = |ms| began + Duration::from_millis(ms);
        let mut ramps = Ramps::default();
        assert_eq!(ramps.due(), None);
        ramps.begin("a", Level::Db(0.0), Level::Db(-10.0), 50, "scene", began);
        assert_eq!(ramps.due(), Some(began));
        assert_eq!(ramps.step(began), [at("a", 0.0, true, false)]);
        assert_eq!(ramps.due(), Some(began + STEP));
        assert_eq!(ramps.step(after(9)), []);
        for (ms, db, is_told) in [
            (10, -2.0, false),
            (20, -4.0, false),
            (30, -6.0, false),
            (40, -8.0, true),
        ] {
            assert_eq!(ramps.step(after(ms)), [at("a", db, is_told, false)]);
        }
        assert_eq!(ramps.step(after(50)), [at("a", -10.0, true, true)]);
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
            [at("a", -1.0, true, false), at("b", -60.0, true, false)]
        );
        ramps.end("a");
        assert_eq!(ramps.step(now + STEP), [at("b", -50.0, false, false)]);
        ramps.end("b");
        assert_eq!(ramps.due(), None);
    }
}
