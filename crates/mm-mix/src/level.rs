//! A level in the row of the devices.

use astack_core::ramp::{GAIN_MS, Ramp, samples};
use astack_core::{Adjust, Insert, SettingError, setting};

/// Changes the level by so many decibels, which it is set to.
pub struct Level(Ramp);

impl Level {
    #[must_use]
    pub fn new(db: f64, is_on: bool, rate: u32) -> Self {
        Self(Ramp::new(target(db, is_on), samples(GAIN_MS, rate.into())))
    }
}

fn target(db: f64, is_on: bool) -> f64 {
    if is_on { setting::gain(db) } else { 1.0 }
}

impl Insert for Level {
    fn latency(&self) -> usize {
        0
    }

    fn process(&mut self, [left, right]: [&mut [f64]; 2], _key: [&[f64]; 2]) {
        for (left, right) in left.iter_mut().zip(right) {
            let gain = self.0.tick();
            *left *= gain;
            *right *= gain;
        }
    }

    fn restart(&mut self) {
        self.0.jump(self.0.target());
    }
}

impl Adjust for Level {
    type Settings = f64;

    fn check(db: &f64) -> Result<(), SettingError> {
        setting::check(&[("level", *db, -100.0, 40.0)])
    }

    fn adjust(&mut self, db: &f64, is_on: bool) {
        if Self::check(db).is_ok() {
            self.0.set(target(*db, is_on));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_takes_no_time() {
        assert_eq!(Level::new(-6.0, true, 96_000).latency(), 0);
    }
}
