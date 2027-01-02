//! Whether what a set-up file names is there, and is there once.

use std::collections::HashSet;

use crate::{Own, Place, Site, Sort, Source, Strip, StripKind, Tap};

const RATES: [u32; 2] = [48_000, 96_000];
const BLOCKS: [usize; 5] = [16, 32, 64, 128, 256];

/// The last one that Windows takes in one group.
const LAST_PROCESSOR: u32 = 63;

/// So low that it is as good as silence.
const LOWEST_DB: f64 = -100.0;

/// All that is wrong with a site.
pub(crate) fn problems(site: &Site) -> Vec<String> {
    let mut problems = Vec::new();
    if !RATES.contains(&site.rate) {
        problems.push(format!(
            "the rate is {}, and 48000 and 96000 are possible",
            site.rate
        ));
    }
    if !BLOCKS.contains(&site.block) {
        problems.push(format!(
            "the block is {}, and 16, 32, 64, 128 and 256 are possible",
            site.block
        ));
    }
    let processors = &site.processors;
    if processors.iter().any(Vec::is_empty) {
        problems.push("the processors for a chain are none".to_owned());
    }
    let of_devices = (site.strips.iter()).flat_map(|strip| &strip.devices);
    let of_devices = of_devices.flat_map(|device| &device.processors);
    for processor in
        (processors.iter().flatten().chain(of_devices)).filter(|one| **one > LAST_PROCESSOR)
    {
        problems.push(format!(
            "there is no processor {processor}: they count from 0 to {LAST_PROCESSOR}"
        ));
    }
    let mut ids = HashSet::new();
    let mut replaced = HashSet::new();
    for strip in &site.strips {
        if !ids.insert(strip.id.as_str()) {
            problems.push(format!("there are two strips {}", strip.id));
        }
        if let Some(address) = &strip.replaces
            && !replaced.insert(address.as_str())
        {
            problems.push(format!(
                "strip {}: {address} is replaced by another strip already",
                strip.id
            ));
        }
        problems.extend(of_strip(site, strip));
    }
    problems.extend(of_outputs(site));
    problems
}

fn of_strip(site: &Site, strip: &Strip) -> Vec<String> {
    let who = format!("strip {}", strip.id);
    let mut problems = Vec::new();
    if !is_plain(&strip.id) {
        problems.push(format!(
            "strip {:?}: an id has small letters, digits and hyphens only",
            strip.id
        ));
    }
    match (&strip.source, strip.kind) {
        (Source::Strips(_), StripKind::Input) => problems.push(format!(
            "{who}: an input takes its sound from the card or a player"
        )),
        (Source::Card(_) | Source::Player, StripKind::Bus) => {
            problems.push(format!("{who}: a bus takes its sound from strips"));
        }
        (Source::Card(channels), StripKind::Input) => problems.extend(of_channels(&who, channels)),
        (Source::Strips(taps), StripKind::Bus) => {
            problems.extend(taps.iter().filter_map(|tap| of_tap(site, &who, tap)));
        }
        (Source::Player, StripKind::Input) => {}
    }
    let mut devices = HashSet::new();
    for device in &strip.devices {
        if !devices.insert(device.id.as_str()) {
            problems.push(format!("{who}: there are two devices {}", device.id));
        }
        let who = format!("{who}, device {}", device.id);
        if !is_plain(&device.id) {
            problems.push(format!(
                "{who}: an id has small letters, digits and hyphens only"
            ));
        }
        problems.extend(device.key.iter().filter_map(|key| of_tap(site, &who, key)));
        if let (
            Some(_),
            Sort::Own(Own::Gain | Own::Compressor | Own::Glue | Own::Multiband | Own::Limiter),
        ) = (&device.key, &device.sort)
        {
            problems.push(format!("{who}: it has no second input for its key"));
        }
        if let (None, Sort::Own(Own::Dfb)) = (&device.key, &device.sort) {
            problems.push(format!("{who}: no key, what the loudspeakers play"));
        }
        match (&device.switch, &device.mute, &device.sort) {
            (None, None, _) => {}
            (.., Sort::Own(_)) => problems.push(format!(
                "{who}: only a plug-in has settings for switch and mute"
            )),
            (switch, mute, _) if switch == mute => {
                problems.push(format!("{who}: switch and mute are the same setting"));
            }
            _ => {}
        }
        if !(LOWEST_DB..=0.0).contains(&device.without_db) {
            problems.push(format!("{who}: without_db goes from {LOWEST_DB} to 0"));
        }
    }
    problems
}

fn of_outputs(site: &Site) -> Vec<String> {
    let mut problems = Vec::new();
    let mut taken = HashSet::new();
    let mut take = |who: &str, card: &[u16]| {
        problems.extend(of_channels(who, card));
        let others = card.iter().filter(|channel| !taken.insert(**channel));
        problems.extend(others.map(|channel| {
            format!("{who}: channel {channel} of the card has another output already")
        }));
    };
    for output in &site.outputs {
        take(&format!("output {}", output.name), &output.card);
    }
    if let Some(card) = &site.pilot {
        take("the pilot", card);
    }
    for output in &site.outputs {
        problems.extend(of_tap(
            site,
            &format!("output {}", output.name),
            &output.from,
        ));
    }
    problems
}

fn of_channels(who: &str, channels: &[u16]) -> Option<String> {
    if !(1..=2).contains(&channels.len()) {
        return Some(format!(
            "{who}: it has {} channels, and one or two are possible",
            channels.len()
        ));
    }
    channels
        .contains(&0)
        .then(|| format!("{who}: the channels of the card are counted from 1"))
}

fn of_tap(site: &Site, who: &str, tap: &Tap) -> Option<String> {
    let Some(strip) = site.strip(&tap.strip) else {
        return Some(format!("{who}: there is no strip {}", tap.strip));
    };
    match &tap.place {
        Place::Behind(id) if !strip.devices.iter().any(|device| device.id == *id) => {
            Some(format!("{who}: strip {} has no device {id}", strip.id))
        }
        _ => None,
    }
}

fn is_plain(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}
