//! The ways of the sound in Live's words, and the same ones in the set-up
//! file's.

use std::collections::BTreeMap;

use mm_set::{Set, Track};
use mm_site::{Place, Site, Strip, Tap};

/// Where a way of Live begins or ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    Nothing,
    /// Channels of the card, counted from 1.
    Card(Vec<u16>),
    Tap(Tap),
}

/// Every track with its address in Live, in the set's order.
pub fn addresses(set: &Set) -> Vec<(String, &Track)> {
    let (mut tracks, mut returns) = (0, 0);
    let address = |track: &Track| {
        let (kind, next) = if track.is_return {
            ("return_tracks", &mut returns)
        } else {
            ("tracks", &mut tracks)
        };
        *next += 1;
        format!("{kind} {}", *next - 1)
    };
    let addresses: Vec<String> = set.tracks.iter().map(address).collect();
    addresses.into_iter().zip(&set.tracks).collect()
}

/// Which strip takes the place of which track.
pub struct Ways<'a> {
    strips: BTreeMap<u32, &'a Strip>,
}

impl<'a> Ways<'a> {
    pub fn new(addresses: &[(String, &Track)], site: &'a Site) -> Self {
        let strip = |address: &String| {
            let address = Some(address.as_str());
            let mut strips = site.strips.iter();
            strips.find(|strip| strip.replaces.as_deref() == address)
        };
        Self {
            strips: addresses
                .iter()
                .filter_map(|(address, track)| Some((track.id, strip(address)?)))
                .collect(),
        }
    }

    pub fn strip(&self, track: &Track) -> Option<&'a Strip> {
        self.strips.get(&track.id).copied()
    }

    /// Reads a way as Live writes it, such as `AudioIn/External/M0` or
    /// `AudioIn/Track.13/PostFxOut`.
    pub fn read(&self, target: &str) -> Result<Way, String> {
        let unknown = || format!("the way {target} is not known");
        let way = target
            .strip_prefix("AudioIn/")
            .or_else(|| target.strip_prefix("AudioOut/"))
            .ok_or_else(unknown)?;
        if way == "None" {
            return Ok(Way::Nothing);
        }
        if let Some(external) = way.strip_prefix("External/") {
            return channels(external).map(Way::Card).ok_or_else(unknown);
        }
        let track = way.strip_prefix("Track.").ok_or_else(unknown)?;
        let (id, place) = track.split_once('/').ok_or_else(unknown)?;
        let id: u32 = id.parse().map_err(|_| unknown())?;
        let place = match place {
            "PreFxOut" => Place::In,
            "PostFxOut" => Place::BeforeFader,
            "TrackOut" => Place::AfterMute,
            _ => return Err(unknown()),
        };
        let strip = self
            .strips
            .get(&id)
            .ok_or_else(|| format!("{target} is a track that no strip takes the place of"))?;
        Ok(Way::Tap(Tap {
            strip: strip.id.clone(),
            place,
        }))
    }
}

/// Live counts single channels from `M0` and pairs from `S0`.
fn channels(external: &str) -> Option<Vec<u16>> {
    if let Some(one) = external.strip_prefix('M') {
        let one: u16 = one.parse().ok()?;
        return Some(vec![one.checked_add(1)?]);
    }
    let pair: u16 = external.strip_prefix('S')?.parse().ok()?;
    let second = pair.checked_add(1)?.checked_mul(2)?;
    Some(vec![second - 1, second])
}
