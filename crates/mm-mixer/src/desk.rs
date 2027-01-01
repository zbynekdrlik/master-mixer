//! Between this mixer and what surfaces say: the set-up file as a list of strips, the
//! settings as its state, and a write as a change.

use mm_mix::LOUDNESS;
use mm_settings::{Change, FADER_DB, Settings, StripSettings, TRIM_DB, What};
use mm_site::{Own, Place, Site, Sort, Source, Strip, StripKind};
use mm_sound::Loud;
use wstack_mixer::serve::No;
use wstack_mixer::{
    Can, Device, DeviceNow, DeviceState, Kind, Level, Loudness, Muting, Now, Range, Reason, Value,
    Write,
};

/// What there is, for surfaces.
pub fn strips(site: &Site) -> Vec<wstack_mixer::Strip> {
    let all = site.strips.iter().map(|strip| wstack_mixer::Strip {
        id: strip.id.clone(),
        kind: match strip.kind {
            StripKind::Input => Kind::Input,
            StripKind::Bus => Kind::Bus,
        },
        name: strip.name.clone(),
        channels: 2,
        replaces: strip.replaces.iter().cloned().collect(),
        can: Can {
            fader: Some(Range::new(*FADER_DB.start(), *FADER_DB.end())),
            mute: Some(Muting {}),
            trim: Some(Range::new(*TRIM_DB.start(), *TRIM_DB.end())),
            pan: Some(Range::new(-1.0, 1.0)),
        },
        into: into(site, strip),
        meter_at: Some("after the mute".into()),
        loudness: LOUDNESS.iter().map(Place::to_string).collect(),
        sound: PLACES.into_iter().map(place).collect(),
        devices: strip.devices.iter().map(device).collect(),
    });
    all.collect()
}

/// Where a strip can be heard. In a chain there is nothing to be had.
const PLACES: [(Place, &str); 4] = [
    (Place::In, "As it comes in"),
    (Place::BeforeFader, "Before the fader"),
    (Place::AfterFader, "After the fader"),
    (Place::AfterMute, "After the mute"),
];

fn place((place, name): (Place, &str)) -> wstack_mixer::Place {
    wstack_mixer::Place {
        id: place.to_string(),
        name: name.to_owned(),
        // Every chain is done within its block.
        late_ms: 0.0,
    }
}

/// The ids of those that hear it.
fn into(site: &Site, strip: &Strip) -> Vec<String> {
    let hears = |other: &&Strip| match &other.source {
        Source::Strips(taps) => taps.iter().any(|tap| tap.strip == strip.id),
        Source::Card(_) | Source::Player => false,
    };
    let all = site.strips.iter().filter(hears);
    all.map(|other| other.id.clone()).collect()
}

fn device(device: &mm_site::Device) -> Device {
    let name = match &device.sort {
        Sort::Own(Own::Gain) => "Gain",
        Sort::Own(Own::Gate) => "Gate",
        Sort::Own(Own::Compressor) => "Compressor",
        Sort::Own(Own::Glue) => "Glue compressor",
        Sort::Own(Own::Multiband) => "Multiband compressor",
        Sort::Own(Own::Limiter) => "Limiter",
        Sort::Plugin(name) => name,
    };
    Device {
        id: device.id.clone(),
        name: name.to_owned(),
        ..Device::default()
    }
}

/// How a strip stands when nobody has moved anything yet.
pub fn now(settings: &StripSettings) -> Now {
    let devices = settings.devices.iter().map(|(id, device)| {
        let now = DeviceNow {
            on: Value::is(device.on),
            state: DeviceState::Runs,
            ..DeviceNow::default()
        };
        (id.clone(), now)
    });
    Now {
        fader: Some(Value::is(level(settings.fader_db))),
        mute: Some(Value::is(settings.muted)),
        trim: Some(Value::is(settings.trim_db)),
        pan: Some(Value::is(settings.pan)),
        devices: devices.collect(),
        ramp: None,
    }
}

pub fn level(fader_db: Option<f64>) -> Level {
    fader_db.map_or(Level::Down, Level::Db)
}

pub fn fader_db(level: Level) -> Option<f64> {
    match level {
        Level::Db(db) => Some(db),
        Level::Down => None,
    }
}

/// What a write changes.
pub fn change(site: &Site, settings: &Settings, write: &Write) -> Result<Change, No> {
    use wstack_mixer::What as Wanted;

    let what = match &write.what {
        Wanted::Fader(level) => What::FaderDb(fader_db(*level)),
        Wanted::Mute(is_muted) => What::Muted(*is_muted),
        Wanted::Trim(db) => What::TrimDb(*db),
        Wanted::Pan(pan) => What::Pan(*pan),
        Wanted::Device { device, on } => {
            let strip = site.strip(&write.strip);
            let mut devices = strip.into_iter().flat_map(|strip| &strip.devices);
            let sort = devices.find(|one| one.id == *device).map(|one| &one.sort);
            if let Some(Sort::Plugin(_)) = sort {
                return Err(cannot("a plug-in cannot be switched while it plays"));
            }
            let strip = settings.strips.get(&write.strip);
            let set = strip.and_then(|strip| strip.devices.get(device));
            let mut set = set.ok_or_else(|| cannot("it is not there"))?.clone();
            set.on = *on;
            let id = device.clone();
            What::Device { id, set }
        }
        Wanted::Setting { .. } => return Err(cannot("no value of a device can be set")),
    };
    Ok(Change {
        strip: write.strip.clone(),
        what,
    })
}

fn cannot(why: &str) -> No {
    No {
        code: Reason::Cannot,
        message: why.to_owned(),
    }
}

/// Silence has no end downwards.
pub fn loudness(loud: Loud) -> Loudness {
    Loudness {
        short: loud.short.unwrap_or(f32::NEG_INFINITY),
        voice: loud.voice.unwrap_or(f32::NEG_INFINITY),
    }
}

/// As surfaces want it: in dB of full scale, one strip after the other.
pub fn peaks(levels: &[[f32; 2]]) -> Vec<f32> {
    levels
        .iter()
        .flatten()
        .map(|level| 20.0 * level.log10())
        .collect()
}
