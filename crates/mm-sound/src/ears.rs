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
/// What a listener still has of the place before, and its way in to the new one.
const TURNS: Duration = Duration::from_millis(20);

pub(crate) struct Listening {
    rate: u32,
    loudness: Vec<(Ears, LoudnessWindow)>,
    sounds: Vec<Sound>,
    /// As much as waits at most.
    room: Vec<f32>,
    tells: Instant,
}

struct Sound {
    ears: Ears,
    at: Option<Tap>,
    /// From when on what it hears is of this place.
    since: Instant,
    /// How many frames came of it, and how many were lost before it.
    frames: u64,
    lost: u64,
    /// When its first one was. Whatever comes late only makes it earlier.
    began: Option<SystemTime>,
}

impl Listening {
    pub fn new(listeners: Listeners, rate: u32) -> Self {
        let loudness = listeners.loudness.into_iter();
        let sounds = listeners.sounds.into_iter().map(|ears| Sound {
            ears,
            at: None,
            since: Instant::now(),
            frames: 0,
            lost: 0,
            began: None,
        });
        Self {
            rate,
            loudness: loudness
                .map(|ears| (ears, LoudnessWindow::new(rate)))
                .collect(),
            sounds: sounds.collect(),
            room: vec![0.0; rate as usize],
            tells: Instant::now(),
        }
    }

    /// Listens to these places and to no other. One that is heard already goes on
    /// without a hole. Of more than there are listeners for the last are left out.
    pub fn want(&mut self, controls: &mut Controls, wanted: &[Tap]) {
        let has = |sounds: &[Sound], tap| sounds.iter().any(|sound| sound.at.as_ref() == Some(tap));
        let new = wanted.iter().filter(|tap| !has(&self.sounds, tap));
        let mut new = new.cloned().collect::<Vec<_>>().into_iter();
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            if sound.at.as_ref().is_some_and(|tap| wanted.contains(tap)) {
                continue;
            }
            let at = new.next();
            if sound.at.is_none() && at.is_none() {
                continue;
            }
            sound.at = at.filter(|tap| {
                let done = controls.listen(nth, Some(tap));
                if let Err(error) = &done {
                    tracing::error!(%error, "there is nothing to hear");
                }
                done.is_ok()
            });
            if sound.at.is_none()
                && let Err(error) = controls.listen(nth, None)
            {
                tracing::error!(%error, "a listener does not stop");
            }
            sound.since = Instant::now() + TURNS;
            sound.began = None;
            (sound.frames, sound.lost) = (0, controls.unheard(nth));
        }
        for tap in new {
            tracing::warn!(at = %tap, "there is nobody left to listen to it");
        }
    }

    /// Takes what came since the last time, and says what there is to tell of it.
    pub fn take(&mut self, controls: &Controls) -> Vec<FromSound> {
        let mut told = Vec::new();
        for (ears, window) in &mut self.loudness {
            let samples = ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            let side = |nth| -> Vec<f32> { samples.iter().skip(nth).step_by(2).copied().collect() };
            window.feed(&side(0), &side(1));
        }
        for (nth, sound) in self.sounds.iter_mut().enumerate() {
            let samples = sound.ears.take(&mut self.room);
            let samples = self.room.get(..samples).unwrap_or_default();
            let heard = sound.heard(samples, self.rate, controls.unheard(nth));
            told.extend(heard.map(FromSound::Heard));
        }
        let now = Instant::now();
        if self.tells <= now {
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

impl Sound {
    /// What was just taken, when it is of the place it is to hear. `unheard` is how
    /// many frames this listener had no room for, ever.
    fn heard(&mut self, samples: &[f32], rate: u32, unheard: u64) -> Option<Heard> {
        let at = self.at.as_ref()?;
        let many = (samples.len() / 2) as u64;
        if many == 0 || Instant::now() < self.since {
            return None;
        }
        // Lost is what came when all this was waiting already.
        let first = self.frames;
        self.frames += many + (unheard - self.lost);
        self.lost = unheard;
        let long = Duration::from_secs_f64((first + many) as f64 / f64::from(rate));
        let began = SystemTime::now().checked_sub(long)?;
        let began = self.began.map_or(began, |before| before.min(began));
        self.began = Some(began);
        let at_us = began.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some(Heard {
            at: at.clone(),
            first,
            began_us: at_us.as_micros() as u64,
            samples: samples.to_vec(),
        })
    }
}
