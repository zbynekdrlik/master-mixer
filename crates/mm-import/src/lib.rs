//! Takes today's settings over from a copy of the set of Live: trims, faders,
//! the values of the devices and the states of the plug-ins.
//!
//! The set-up file says which strip takes the place of which track. What the set
//! has and the mixer would not have is a problem and not a loss nobody hears of:
//! a device without a counterpart, a value that is not understood, a way that is
//! another one, a track nobody thought of.

mod line;
mod live;
mod ways;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use mm_set::{Device, Kind, Monitoring, Plugin, Set, Track, to_db};
use mm_settings::{DeviceSettings, PluginState, Settings, StripSettings, Values};
use mm_site::{Own, Place, Site, Sort, Source, Strip, Tap};

use line::{Item, nothing_besides};
use ways::{Way, Ways};

/// A level that changes the sound by no more than this, in dB, changes nothing.
const NOTHING_DB: f64 = 0.005;

/// What keeps the set from being taken over.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct ImportError(Vec<String>);

impl ImportError {
    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the set cannot be taken over: {}", self.0.join("; "))
    }
}

/// Strips that stand for a track of which nobody here understands all devices, such as
/// those of Max, or values that a macro moves.
#[derive(Clone, Debug)]
pub struct ByHand {
    /// The set that their settings were read from by somebody. They hold only as long
    /// as the track is as it is there.
    pub as_in: Set,
    pub strips: BTreeMap<String, StripSettings>,
}

/// The settings of `site` as they are in `set`. `left_out` has the tracks that
/// no strip takes the place of, by their address in Live such as `tracks 7`,
/// each with the reason, and `by_hand` those whose settings are written by hand.
///
/// # Errors
///
/// With everything that could not be taken over.
pub fn import(
    set: &Set,
    site: &Site,
    left_out: &BTreeMap<String, String>,
    by_hand: &BTreeMap<String, ByHand>,
) -> Result<Settings, ImportError> {
    let addresses = ways::addresses(set);
    let ways = Ways::new(&addresses, site);
    let mut problems = set.besides.clone();
    problems.extend(unaccounted(&addresses, site, &ways, left_out, by_hand));
    let mut settings = Settings::default();
    for (address, track) in &addresses {
        if track.soloed {
            problems.push(format!(
                "{address}: it is soloed, which silences the others"
            ));
        }
        if let Some(hand) = by_hand.get(address) {
            let others = not_as_it_was(hand, address, track);
            problems.extend(others.iter().map(|other| format!("{address}: {other}")));
        }
        let Some(strip) = ways.strip(track) else {
            continue;
        };
        let mut wrong = |problem: String| problems.push(format!("strip {}: {problem}", strip.id));
        if track.automated {
            wrong("something in its track moves by itself".to_owned());
        }
        track.besides.iter().cloned().for_each(&mut wrong);
        other_ways(set, site, &ways, track, strip)
            .into_iter()
            .for_each(&mut wrong);
        match strip_settings(&ways, track, strip, site.channels(strip) == 1) {
            Ok(found) => {
                settings.strips.insert(strip.id.clone(), found);
            }
            Err(problem) => wrong(problem),
        }
    }
    for (id, strip) in by_hand.values().flat_map(|hand| &hand.strips) {
        if settings.strips.insert(id.clone(), strip.clone()).is_some() {
            problems.push(format!("strip {id}: it has its settings twice"));
        }
    }
    problems.extend(before_a_trim(site, &settings));
    if problems.is_empty() {
        problems = settings.problems(site);
    }
    if problems.is_empty() {
        Ok(settings)
    } else {
        Err(ImportError(problems))
    }
}

/// Why what is written by hand does not hold any more.
fn not_as_it_was(hand: &ByHand, address: &str, track: &Track) -> Vec<String> {
    if track.is_return {
        let problem = "a return cannot be written by hand, as what is sent to it is not compared";
        return vec![problem.to_owned()];
    }
    let was = ways::addresses(&hand.as_in);
    let Some((_, was)) = was.iter().find(|(there, _)| there == address) else {
        return vec!["it is not in the set that its settings were read from".to_owned()];
    };
    let mut others = track.changes(was);
    if track.automated {
        others.push("something in it moves by itself".to_owned());
    }
    others
}

/// By which ways each track can be heard as it stands in `set`, in words, by its
/// address. When one is left out that has any, its sound may be missing.
///
/// A device of Max can send the sound on by itself, whatever the track's fader
/// and mute do. What it does is not known here, so each that is on is named.
#[must_use]
pub fn heard(set: &Set) -> BTreeMap<String, Vec<String>> {
    let ways = |track: &Track| {
        let open = is_open(set, track).then(|| "it is open".to_owned());
        let max = max_devices(track.heard());
        let max = max.into_iter().map(|name| format!("{name} is on in it"));
        open.into_iter().chain(max).collect()
    };
    let tracks = ways::addresses(set).into_iter();
    tracks
        .map(|(address, track)| (address, ways(track)))
        .collect()
}

/// Whether something of a track is heard by Live's own ways: it plays somewhere
/// or sends to a return, and is open there. Live takes what is sent before the
/// fader before the mute as well.
fn is_open(set: &Set, track: &Track) -> bool {
    let up = track.fader_db.is_some() && !track.muted;
    let mut sends = track.sends_db.iter().zip(&set.sends_before_fader);
    (up && track.output != "AudioOut/None")
        || sends.any(|(db, before)| db.is_some() && (up || *before))
}

/// The names of the devices of Max that are on, also in the chains that are heard.
fn max_devices<'a>(devices: impl Iterator<Item = &'a Device>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for device in devices.filter(|device| device.on) {
        match &device.kind {
            Kind::Rack(chains) => {
                let heard = chains.iter().filter(|chain| chain.heard);
                names.extend(heard.flat_map(|chain| max_devices(chain.devices.iter())));
            }
            Kind::Own { tag, values } if tag.starts_with("MxDevice") => {
                let file = values.get("PatchSlot/Value/MxPatchRef/FileRef/RelativePath");
                let name = file.and_then(|file| file.rsplit('/').next());
                names.insert(name.unwrap_or("a device of Max").to_owned());
            }
            Kind::Own { .. } | Kind::Plugin(_) => {}
        }
    }
    names
}

/// Tracks nobody thought of, and names of tracks that are not there.
fn unaccounted(
    addresses: &[(String, &Track)],
    site: &Site,
    ways: &Ways,
    left_out: &BTreeMap<String, String>,
    by_hand: &BTreeMap<String, ByHand>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (address, track) in addresses {
        let strip = ways.strip(track);
        let what = [
            left_out
                .contains_key(address)
                .then(|| "it is left out".to_owned()),
            by_hand
                .contains_key(address)
                .then(|| "its settings are written by hand".to_owned()),
            strip.map(|strip| format!("strip {} takes its place", strip.id)),
        ];
        match &what.into_iter().flatten().collect::<Vec<_>>()[..] {
            [] => problems.push(format!(
                "{address}: no strip takes its place, and it is not left out"
            )),
            [_] => {}
            more => problems.push(format!("{address}: {}", more.join(", and "))),
        }
    }
    let there = |address: &str| addresses.iter().any(|(there, _)| there == address);
    let gone = left_out.keys().filter(|address| !there(address));
    problems.extend(gone.map(|address| format!("{address}: it is left out and not in the set")));
    let gone = by_hand.keys().filter(|address| !there(address));
    problems.extend(gone.map(|address| {
        format!("{address}: its settings are written by hand, and it is not in the set")
    }));
    let is_by_hand = |strip: &Strip| {
        let mut hands = by_hand.values();
        hands.any(|hand| hand.strips.contains_key(&strip.id))
    };
    for strip in &site.strips {
        let problem = match &strip.replaces {
            Some(address) if there(address) => continue,
            Some(address) => format!("{address} is not in the set"),
            None if is_by_hand(strip) => continue,
            None => "it takes the place of no track".to_owned(),
        };
        problems.push(format!("strip {}: {problem}", strip.id));
    }
    problems
}

/// Live gives the sound of a track before its devices, and so before what is the
/// strip's trim. The mixer gives it behind the trim, which has to change nothing.
fn before_a_trim(site: &Site, settings: &Settings) -> Vec<String> {
    let mut problems = Vec::new();
    for strip in &site.strips {
        let source = match &strip.source {
            Source::Strips(taps) => &taps[..],
            Source::Card(_) | Source::Player => &[],
        };
        let keys = strip
            .devices
            .iter()
            .filter_map(|device| device.key.as_ref());
        for tap in source.iter().chain(keys) {
            let trim = settings.strips.get(&tap.strip).map(|from| from.trim_db);
            if let (Place::In, Some(db)) = (&tap.place, trim)
                && !is_nothing(db)
            {
                problems.push(format!(
                    "strip {}: the set takes {} before its trim of {db:.2} dB, and the mixer behind it",
                    strip.id, tap.strip
                ));
            }
        }
    }
    problems
}

/// Whether a track lets through what its strip lets through.
fn monitoring(ways: &Ways, track: &Track, strip: &Strip) -> Result<(), String> {
    let input = track.input.as_deref().unwrap_or("AudioIn/None");
    if track.is_return || ways.read(input) == Ok(Way::Nothing) {
        return Ok(());
    }
    let player = strip.source == Source::Player;
    let problem = match track.monitoring {
        Some(Monitoring::Off) if player => return Ok(()),
        Some(Monitoring::In) if !player => return Ok(()),
        _ if player => "its track lets an input through besides what it plays",
        Some(Monitoring::Off) => "its track lets nothing of its input through",
        Some(Monitoring::Auto) => "its track lets its input through only while it is armed",
        _ => "its track does not say when it lets its input through",
    };
    Err(problem.to_owned())
}

/// Where the ways of a track are others than those of the strip.
fn other_ways(set: &Set, site: &Site, ways: &Ways, track: &Track, strip: &Strip) -> Vec<String> {
    let mut problems = Vec::new();
    match sources(set, ways, track, strip) {
        Ok(Some(source)) if !same(&source, &strip.source) => problems.push(format!(
            "its sound comes from {} in the set, and from {} in the set-up file",
            words(&source),
            words(&strip.source)
        )),
        Ok(_) => {}
        Err(problem) => problems.push(problem),
    }
    problems.extend(monitoring(ways, track, strip).err());
    let played = match ways.read(&track.output) {
        Ok(Way::Nothing) => None,
        Ok(Way::Card(card)) => Some(card),
        Ok(Way::Tap(tap)) => {
            problems.push(format!("it plays into {tap}"));
            None
        }
        Err(problem) => {
            problems.push(problem);
            None
        }
    };
    let from = Tap {
        strip: strip.id.clone(),
        place: Place::AfterMute,
    };
    let mut outputs = site.outputs.iter();
    if let Some(card) = &played
        && !outputs.any(|output| output.card == *card && output.from == from)
    {
        problems.push(format!(
            "the set plays it on {}, and the set-up file does not",
            words(&Source::Card(card.clone()))
        ));
    }
    for output in &site.outputs {
        if output.from.strip == strip.id && played.as_ref() != Some(&output.card) {
            problems.push(format!(
                "the set-up file plays it on {}, and the set does not",
                words(&Source::Card(output.card.clone()))
            ));
        }
    }
    problems
}

/// Where the set takes the sound of a track from. `None` for a player: what it
/// plays is no way.
fn sources(set: &Set, ways: &Ways, track: &Track, strip: &Strip) -> Result<Option<Source>, String> {
    if strip.source == Source::Player {
        return Ok(None);
    }
    if track.is_return {
        return sends(set, ways, track).map(Source::Strips).map(Some);
    }
    let input = track.input.as_deref().unwrap_or("AudioIn/None");
    Ok(Some(match ways.read(input)? {
        Way::Nothing => Source::Strips(Vec::new()),
        Way::Card(card) => Source::Card(card),
        Way::Tap(tap) => Source::Strips(vec![tap]),
    }))
}

/// What is sent to a return by the tracks that a strip takes the place of.
fn sends(set: &Set, ways: &Ways, to: &Track) -> Result<Vec<Tap>, String> {
    let mut returns = set.tracks.iter().filter(|track| track.is_return);
    let number = returns.position(|track| track.id == to.id).unwrap_or(0);
    let before = set.sends_before_fader.get(number).copied();
    let mut taps = Vec::new();
    for track in &set.tracks {
        let (Some(strip), Some(Some(db))) = (ways.strip(track), track.sends_db.get(number)) else {
            continue;
        };
        if !is_nothing(*db) {
            return Err(format!("strip {} sends {db:.2} dB to it", strip.id));
        }
        taps.push(Tap {
            strip: strip.id.clone(),
            place: if before == Some(true) {
                Place::BeforeFader
            } else {
                Place::AfterMute
            },
        });
    }
    Ok(taps)
}

/// Whether two beginnings are the same; the order of a sum does not matter.
fn same(one: &Source, other: &Source) -> bool {
    match (one, other) {
        (Source::Strips(one), Source::Strips(other)) => {
            one.len() == other.len() && one.iter().all(|tap| other.contains(tap))
        }
        _ => one == other,
    }
}

fn words(source: &Source) -> String {
    let list = |words: Vec<String>| words.join(" and ");
    match source {
        Source::Card(card) => format!(
            "channel {} of the card",
            list(card.iter().map(u16::to_string).collect())
        ),
        Source::Player => "a player".to_owned(),
        Source::Strips(taps) if taps.is_empty() => "nowhere".to_owned(),
        Source::Strips(taps) => list(taps.iter().map(Tap::to_string).collect()),
    }
}

fn strip_settings(
    ways: &Ways,
    track: &Track,
    strip: &Strip,
    mono: bool,
) -> Result<StripSettings, String> {
    let mut line = line::line(&track.devices, mono)?.into_iter().peekable();
    // The device that comes next in the set when a gain of the strip is set.
    let next = |from: usize| {
        let mut sorts = strip.devices.iter().skip(from).map(|device| &device.sort);
        sorts.find(|sort| **sort != Sort::Own(Own::Gain))
    };
    // What comes before the first device is the trim.
    let trim = gains(&mut line, next(0));
    let mut devices = BTreeMap::new();
    for (number, device) in strip.devices.iter().enumerate() {
        let gain = gains(&mut line, next(number));
        let settings = if device.sort == Sort::Own(Own::Gain) {
            DeviceSettings {
                on: true,
                values: Values::GainDb(level(gain)?),
            }
        } else {
            no_gain(gain, &format!("before device {}", device.id))?;
            let found = counterpart(&mut line, device)?;
            let values = nothing_besides(&found.besides)
                .and_then(|()| values(found))
                .map_err(|problem| format!("{}: {problem}", device.id))?;
            key(ways, found, device)?;
            DeviceSettings {
                on: is_on(found, device)?,
                values,
            }
        };
        devices.insert(device.id.clone(), settings);
    }
    no_gain(gains(&mut line, None), "behind its last device")?;
    if let Some(Item::Device(device)) = line.next() {
        return Err(format!(
            "the set has {} behind its last device",
            device.what()
        ));
    }
    Ok(StripSettings {
        trim_db: level(trim)?,
        pan: track.pan,
        fader_db: track.fader_db,
        muted: track.muted,
        devices,
    })
}

type Line<'a> = std::iter::Peekable<std::vec::IntoIter<Item<'a>>>;

/// Takes the gains that come before a device of the sort `until`, as one.
/// Devices on the way that are off are passed by. It ends before any other
/// device that is on, too, so that nothing heard is passed by.
fn gains(line: &mut Line, until: Option<&Sort>) -> f64 {
    let mut all = 1.0;
    loop {
        match line.peek() {
            Some(Item::Gain(gain)) => all *= gain,
            Some(Item::Device(device))
                if !device.on && until.is_none_or(|sort| !is(device, sort)) => {}
            _ => return all,
        }
        line.next();
    }
}

fn level(gain: f64) -> Result<f64, String> {
    if gain > 0.0 {
        Ok(to_db(gain))
    } else {
        Err("a gain that is silence".to_owned())
    }
}

fn is_nothing(db: f64) -> bool {
    db.abs() <= NOTHING_DB
}

fn no_gain(gain: f64, place: &str) -> Result<(), String> {
    let db = level(gain)?;
    if !is_nothing(db) {
        return Err(format!("the set has a gain of {db:.2} dB {place}"));
    }
    Ok(())
}

/// The next device in the set, which has to be of the sort of `device`.
fn counterpart<'a>(line: &mut Line<'a>, device: &mm_site::Device) -> Result<&'a Device, String> {
    match line.next() {
        Some(Item::Device(found)) if is(found, &device.sort) => Ok(found),
        Some(Item::Device(found)) => Err(format!(
            "the set has {} where device {} should be",
            found.what(),
            device.id
        )),
        _ => Err(format!("the set has no device {}", device.id)),
    }
}

fn is(found: &Device, sort: &Sort) -> bool {
    match (&found.kind, sort) {
        (Kind::Plugin(plugin), Sort::Plugin(name)) => plugin.name == *name,
        (Kind::Own { tag, .. }, Sort::Own(own)) => match own {
            Own::Gate => tag == "Gate",
            Own::Compressor => tag == "Compressor2",
            Own::Glue => tag == "GlueCompressor",
            Own::Multiband => tag == "MultibandDynamics",
            Own::Limiter => tag == "Limiter",
            // Live has dfb as a plug-in, and its settings are not read out of that: a set-up
            // file that has it as a part of the mixer is not for an import.
            Own::Gain | Own::Dfb => false,
        },
        _ => false,
    }
}

/// One with a setting that switches it may be on in Live, and off by that.
fn is_on(found: &Device, device: &mm_site::Device) -> Result<bool, String> {
    let Kind::Plugin(plugin) = &found.kind else {
        return Ok(found.on);
    };
    let of = |no| format!("device {}: {no}", device.id);
    // How that one stands comes from the strip.
    if let Some(title) = &device.mute {
        setting(plugin, title).map_err(of)?;
    }
    let Some(title) = &device.switch else {
        return Ok(found.on);
    };
    match setting(plugin, title).map_err(of)? {
        "0" => Ok(false),
        "1" => Ok(found.on),
        at => Err(of(format!(
            "its {title} is {at} in the set, and a switch is 0 or 1"
        ))),
    }
}

/// The value of this setting of a plug-in in the set.
fn setting<'a>(plugin: &'a Plugin, title: &str) -> Result<&'a str, String> {
    let mut all = plugin.settings.iter().filter(|(is, _)| is == title);
    match (all.next(), all.next()) {
        (Some((_, at)), None) => Ok(at),
        (None, _) => Err(format!("the set has no {title} of it")),
        (Some(_), Some(_)) => Err(format!("it has two settings {title} in the set")),
    }
}

fn values(device: &Device) -> Result<Values, String> {
    match &device.kind {
        Kind::Plugin(plugin) => Ok(Values::Plugin(PluginState(plugin.state.clone()))),
        Kind::Own { tag, values } => match tag.as_str() {
            "Gate" => live::gate(values).map(Values::Gate),
            "Compressor2" => live::compressor(values).map(Values::Compressor),
            other => Err(format!("the values of {other} are not taken over yet")),
        },
        Kind::Rack(_) => Err("a rack is no device".to_owned()),
    }
}

/// Whether the second input of a device takes its sound from the same place.
fn key(ways: &Ways, found: &Device, device: &mm_site::Device) -> Result<(), String> {
    let words = |tap: Option<&Tap>| tap.map_or_else(|| "nowhere".to_owned(), Tap::to_string);
    let way = match &found.second_input {
        Some(target) => ways.read(target)?,
        None => Way::Nothing,
    };
    let tap = match &way {
        Way::Nothing => None,
        Way::Tap(tap) => Some(tap),
        Way::Card(_) => return Err(format!("device {}: its key is the card", device.id)),
    };
    if tap == device.key.as_ref() {
        return Ok(());
    }
    Err(format!(
        "device {}: its key comes from {} in the set, and from {} in the set-up file",
        device.id,
        words(tap),
        words(device.key.as_ref())
    ))
}
