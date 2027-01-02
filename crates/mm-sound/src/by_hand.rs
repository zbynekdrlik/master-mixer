//! For the tests: a mixer that plays when it is told to.

#![allow(clippy::unwrap_used, reason = "a test may fail this way")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mm_mix::{Controls, Listeners, Mixer, Plan, Sound};
use mm_settings::{Settings, StripSettings};
use mm_site::Site;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

pub(crate) const BLOCK: usize = 128;
/// Each strip is this much louder than the one before.
pub(crate) const STEP: f32 = 0.05;

pub(crate) struct Played {
    pub sound: Sound,
    pub controls: Controls,
    pub listeners: Option<Listeners>,
    /// How many frames were played.
    pub start: u64,
}

impl Played {
    /// With the strips s1, s2 and so on.
    pub fn new(strips: usize) -> Self {
        let strips = (1..=strips).map(|nth| {
            format!("[[strip]]\nid = \"s{nth}\"\nname = \"S\"\nkind = \"input\"\ncard = [{nth}]\n")
        });
        Self::with(&strips.collect::<String>())
    }

    /// With these, as they stand in a set-up file.
    pub fn with(strips: &str) -> Self {
        let site = format!("name = \"Test\"\nrate = 96000\nblock = {BLOCK}\n{strips}");
        let site = Site::parse(&site).unwrap();
        let strip = StripSettings {
            trim_db: 0.0,
            pan: 0.0,
            fader_db: Some(0.0),
            muted: false,
            devices: std::collections::BTreeMap::new(),
        };
        let strips = (site.strips.iter()).map(|has| (has.id.clone(), strip.clone()));
        let settings = Settings {
            strips: strips.collect(),
        };
        let plan = Plan::new(&site, &settings, &[]).unwrap();
        let none = Vec::<astack_host::DirectChain>::new;
        let Mixer {
            sound,
            controls,
            listeners,
        } = plan.build(none(), none()).unwrap();
        Self {
            sound,
            controls,
            listeners: Some(listeners),
            start: 0,
        }
    }

    pub fn pass(&mut self, blocks: usize) {
        play(&mut self.sound, &self.controls, &mut self.start, blocks);
    }
}

pub(crate) fn play(sound: &mut Sound, controls: &Controls, start: &mut u64, blocks: usize) {
    for _ in 0..blocks {
        for nth in 1.. {
            let Some(strip) = controls.strip(&format!("s{nth}")) else {
                break;
            };
            for side in sound.engine.input(strip, BLOCK) {
                side.fill(f64::from(STEP) * f64::from(nth));
            }
        }
        sound.engine.process(*start, BLOCK, &[]);
        *start += BLOCK as u64;
    }
}

/// Counts what is told as an error while this is done.
pub(crate) fn errors(what: impl FnOnce()) -> usize {
    struct Errors(Arc<AtomicUsize>);
    impl Subscriber for Errors {
        fn enabled(&self, of: &Metadata<'_>) -> bool {
            *of.level() == Level::ERROR
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &Event<'_>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }
    let all = Arc::new(AtomicUsize::new(0));
    tracing::subscriber::with_default(Errors(Arc::clone(&all)), what);
    all.load(Ordering::Relaxed)
}
