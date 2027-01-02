//! From the two files to the graph.

use std::collections::{BTreeMap, BTreeSet};

use astack_core::{Beside, SettingError};
use astack_dynamics::{Compressor, Gate, Glue, Multiband, SumLimiter};
use astack_graph::{ChangeError, Key, Layout, LayoutError, StripId};
use mm_settings::{DeviceSettings, Settings, Values};
use mm_site::{Place, Site, Source, Tap};

use crate::level::Level;
use crate::listen::Listening;
use crate::mixer::{Channel, Controls, Handle, Mixer, Sound};
use crate::pilot::Pilot;
use crate::row::{Chain, Filter, Link, Row};

/// How much a player has ahead, in seconds.
const AHEAD: u32 = 2;

/// Why there is no such mixer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PlanError {
    #[error("the settings are not those of this set-up file: {}", .0.join("; "))]
    Settings(Vec<String>),
    #[error("there is no {0}")]
    NoPlace(Tap),
    #[error("{given} chains of plug-ins were given, and there are {needed}")]
    Chains { given: usize, needed: usize },
    #[error("{given} filters were given, and there are {needed}")]
    Filters { given: usize, needed: usize },
    #[error(transparent)]
    Setting(#[from] SettingError),
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error(transparent)]
    Change(#[from] ChangeError),
}

/// A mixer that is not made yet, as its plug-ins are missing.
pub struct Plan<'a> {
    site: &'a Site,
    settings: &'a Settings,
    /// Places whose sound somebody wants beside the outputs.
    also: &'a [Tap],
    rows: BTreeMap<&'a str, Row<'a>>,
}

impl<'a> Plan<'a> {
    /// # Errors
    ///
    /// Fails for settings that are not those of `site`, and for a place in `also`
    /// that is not there.
    pub fn new(site: &'a Site, settings: &'a Settings, also: &'a [Tap]) -> Result<Self, PlanError> {
        let problems = settings.problems(site);
        if !problems.is_empty() {
            return Err(PlanError::Settings(problems));
        }
        let mut tapped: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for tap in taps(site).chain(also) {
            if let Place::Behind(device) = &tap.place {
                tapped.entry(&tap.strip).or_default().insert(device);
            }
        }
        let rows = site.strips.iter().filter_map(|strip| {
            let tapped = tapped.remove(strip.id.as_str()).unwrap_or_default();
            let settings = settings.strips.get(&strip.id)?;
            Some((strip.id.as_str(), Row::new(strip, settings, &tapped)))
        });
        let plan = Self {
            site,
            settings,
            also,
            rows: rows.collect(),
        };
        also.iter().try_for_each(|tap| plan.place(tap).map(drop))?;
        Ok(plan)
    }

    /// The chains of plug-ins it needs, in the order in which
    /// [`build`](Self::build) wants them.
    #[must_use]
    pub fn chains(&self) -> Vec<Chain> {
        let chains = self.all().filter_map(|link| match link {
            Link::Chain { chain, .. } => Some(chain.clone()),
            Link::Own { .. } | Link::Filter { .. } => None,
        });
        chains.collect()
    }

    /// The filters it needs, in the order in which [`build`](Self::build) wants them.
    #[must_use]
    pub fn filters(&self) -> Vec<Filter> {
        let filters = self.all().filter_map(|link| match link {
            Link::Filter { filter, .. } => Some(filter.clone()),
            Link::Own { .. } | Link::Chain { .. } => None,
        });
        filters.collect()
    }

    fn all(&self) -> impl Iterator<Item = &Link<'a>> {
        let strips = self.site.strips.iter();
        strips.flat_map(|strip| self.links(&strip.id))
    }

    /// Makes the mixer, with everything set before its first block.
    ///
    /// # Errors
    ///
    /// Fails when `hosted` are not as many as the [`chains`](Self::chains) or `filters`
    /// not as many as the [`filters`](Self::filters), for sound that goes in a circle, and
    /// for a setting that a device refuses.
    pub fn build(
        self,
        hosted: Vec<impl Beside + 'static>,
        filters: Vec<impl Beside + 'static>,
    ) -> Result<Mixer, PlanError> {
        let (given, needed) = (hosted.len(), self.chains().len());
        if given != needed {
            return Err(PlanError::Chains { given, needed });
        }
        let (given, needed) = (filters.len(), self.filters().len());
        if given != needed {
            return Err(PlanError::Filters { given, needed });
        }
        let (mut hosted, mut filters) = (hosted.into_iter(), filters.into_iter());
        let rate = self.site.rate;
        let mut layout = Layout::new(rate, self.site.block, astack_graph::Plan::Early);
        let mut strips = BTreeMap::new();
        let mut feeds = BTreeMap::new();
        for strip in &self.site.strips {
            let id = match &strip.source {
                Source::Card(_) => layout.input(),
                Source::Strips(_) => layout.bus(),
                Source::Player => {
                    let (id, feed) = layout.player((AHEAD * rate) as usize);
                    feeds.insert(strip.id.clone(), feed);
                    id
                }
            };
            strips.insert(strip.id.clone(), id);
        }

        let (mut own, mut beside) = (BTreeMap::new(), Vec::new());
        let mut sets = Vec::new();
        for strip in &self.site.strips {
            let id = at(&strips, &strip.id)?;
            for (nth, link) in self.links(&strip.id).iter().enumerate() {
                let key = match link.key() {
                    None => Key::None,
                    Some(tap) => {
                        let place = self.place(tap)?;
                        let from = at(&strips, &tap.strip)?.at(place);
                        if self.is_heard_at(tap, &strip.id, nth) {
                            Key::BlockBefore(from)
                        } else {
                            Key::Now(from)
                        }
                    }
                };
                // As many were given as there are.
                match link {
                    Link::Chain { chain, .. } => {
                        let hosted = hosted.next();
                        let hosted = hosted.map(|hosted| layout.beside(id, hosted, key));
                        beside.extend(hosted.map(|id| (chain.to_string(), id)));
                    }
                    Link::Filter { filter, .. } => {
                        let given = filters.next();
                        let given = given.map(|given| layout.beside(id, given, key));
                        beside.extend(given.map(|id| (filter.to_string(), id)));
                    }
                    Link::Own { device, set } => {
                        let name = (strip.id.clone(), device.id.clone());
                        let handle = ours(&mut layout, rate, (id, key), set)?;
                        sets.extend(handle.map(|handle| (handle, *set)));
                        own.extend(handle.map(|handle| (name, handle)));
                    }
                }
            }
        }
        for strip in &self.site.strips {
            if let Source::Strips(taps) = &strip.source {
                for tap in taps {
                    let from = at(&strips, &tap.strip)?.at(self.place(tap)?);
                    layout.send(from, at(&strips, &strip.id)?);
                }
            }
        }
        let mut channels = Vec::new();
        for output in &self.site.outputs {
            let from = at(&strips, &output.from.strip)?.at(self.place(&output.from)?);
            channels.extend(Channel::of(
                layout.output(from, None),
                &output.card,
                self.site.block,
            ));
        }
        let mut places = Vec::new();
        for tap in self.also {
            let from = at(&strips, &tap.strip)?.at(self.place(tap)?);
            places.push(layout.output(from, None));
        }

        let order = self.site.strips.iter();
        let order = order.filter_map(|strip| {
            let id = strips.get(&strip.id).copied();
            Some((strip.id.as_str(), id?))
        });
        let listening = Listening::new(&mut layout, rate, &order.collect::<Vec<_>>());
        let (engine, mut graph) = layout.build()?;
        let mut change = listening.begin(graph.change());
        for (name, settings) in &self.settings.strips {
            let id = at(&strips, name)?;
            change = change
                .trim(id, settings.trim_db)
                .pan(id, settings.pan)
                .fader(id, settings.fader_db.unwrap_or(f64::NEG_INFINITY))
                .mute(id, settings.muted);
        }
        for (handle, set) in sets {
            change = handle.set(change, set);
        }
        change.give()?;
        let sound = Sound {
            engine,
            channels,
            pilot: (self.site.pilot.as_ref()).map(|card| Pilot::new(card.clone(), rate)),
            places,
        };
        let controls = Controls {
            graph,
            feeds,
            strips,
            own,
            beside,
            sounds: listening.sounds,
        };
        Ok(Mixer {
            sound,
            controls,
            listeners: listening.listeners,
        })
    }

    fn links(&self, strip: &str) -> &[Link<'a>] {
        self.rows.get(strip).map_or(&[], |row| &row.links)
    }

    fn place(&self, tap: &Tap) -> Result<astack_graph::Place, PlanError> {
        let row = self.rows.get(tap.strip.as_str());
        let place = row.and_then(|row| row.place(&tap.place));
        place.ok_or_else(|| PlanError::NoPlace(tap.clone()))
    }

    /// Whether what comes out of a device is heard at a place, so that the sound
    /// there is not known before the device is done.
    fn is_heard_at(&self, tap: &Tap, strip: &str, nth: usize) -> bool {
        // Of each strip, behind how many links it is heard.
        let mut heard = BTreeMap::from([(strip, nth + 1)]);
        let is_heard = |heard: &BTreeMap<&str, usize>, tap: &Tap| {
            let (from, row) = (
                heard.get(tap.strip.as_str()),
                self.rows.get(tap.strip.as_str()),
            );
            (from.zip(row)).is_some_and(|(from, row)| row.depth(&tap.place) >= *from)
        };
        loop {
            let further = self.site.strips.iter().filter(|strip| match &strip.source {
                Source::Strips(taps) => {
                    !heard.contains_key(strip.id.as_str())
                        && taps.iter().any(|tap| is_heard(&heard, tap))
                }
                Source::Card(_) | Source::Player => false,
            });
            let further: Vec<_> = further.map(|strip| (strip.id.as_str(), 0)).collect();
            if further.is_empty() {
                return is_heard(&heard, tap);
            }
            heard.extend(further);
        }
    }
}

/// Every place that the set-up file takes sound from.
fn taps(site: &Site) -> impl Iterator<Item = &Tap> {
    let strips = site.strips.iter().flat_map(|strip| {
        let sources = match &strip.source {
            Source::Strips(taps) => taps.as_slice(),
            Source::Card(_) | Source::Player => &[],
        };
        let keys = strip
            .devices
            .iter()
            .filter_map(|device| device.key.as_ref());
        sources.iter().chain(keys)
    });
    strips.chain(site.outputs.iter().map(|output| &output.from))
}

fn at(strips: &BTreeMap<String, StripId>, name: &str) -> Result<StripId, PlanError> {
    let strip = || Tap {
        strip: name.to_owned(),
        place: Place::In,
    };
    strips
        .get(name)
        .copied()
        .ok_or_else(|| PlanError::NoPlace(strip()))
}

/// Puts a device of ours behind the others of a strip.
fn ours(
    layout: &mut Layout,
    rate: u32,
    (strip, key): (StripId, Key),
    set: &DeviceSettings,
) -> Result<Option<Handle>, PlanError> {
    Ok(match &set.values {
        Values::GainDb(db) => {
            let level = Level::new(*db, set.on, rate);
            Some(Handle::Level(layout.device(strip, level, key)))
        }
        Values::Gate(gate) => {
            let gate = Gate::new(gate, rate)?;
            Some(Handle::Gate(layout.device(strip, gate, key)))
        }
        Values::Compressor(compressor) => {
            let compressor = Compressor::new(compressor, rate)?;
            Some(Handle::Compressor(layout.device(strip, compressor, key)))
        }
        Values::Glue(glue) => {
            let glue = Glue::new(glue, rate)?;
            Some(Handle::Glue(layout.device(strip, glue, key)))
        }
        Values::Limiter(limiter) => {
            let limiter = SumLimiter::new(limiter, rate)?;
            Some(Handle::Limiter(layout.device(strip, limiter, key)))
        }
        Values::Multiband(bands) => {
            let bands = Multiband::new(bands, rate)?;
            Some(Handle::Multiband(layout.device(strip, bands, key)))
        }
        // These compute beside the sound.
        Values::Dfb(_) | Values::Plugin(_) => None,
    })
}
