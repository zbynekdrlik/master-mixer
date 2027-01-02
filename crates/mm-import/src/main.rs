//! `mm-import <copy.als> <set-up.toml> <left-out.toml> [<by-hand.toml>]` prints the
//! settings that are in the copy of the set, or all that keeps it from being taken over.
//!
//! The third file has the tracks that nothing takes the place of, each with the
//! reason: `"tracks 7" = "the reverb comes later"`.
//!
//! The fourth has the strips that stand for a track nobody here can read, as
//! `strips.<id>` below `["tracks 9"]`. They hold as long as that track is as it is in
//! the copy that `as-in` names, a file beside this one.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mm_import::{ByHand, ImportError, heard, import};
use mm_set::Set;
use mm_settings::StripSettings;
use mm_site::{Site, SiteError};

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let (set, site, left_out, by_hand) = match &files[..] {
        [set, site, left_out] => (set, site, left_out, None),
        [set, site, left_out, by_hand] => (set, site, left_out, Some(by_hand.as_path())),
        _ => {
            eprintln!("mm-import <copy.als> <set-up.toml> <left-out.toml> [<by-hand.toml>]");
            return ExitCode::from(2);
        }
    };
    match run(set, site, left_out, by_hand) {
        Ok(settings) => {
            println!("{settings}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            let site = error.downcast_ref().map(SiteError::problems);
            let set = error.downcast_ref().map(ImportError::problems);
            match site.or(set) {
                Some(problems) => problems.iter().for_each(|problem| eprintln!("{problem}")),
                None => eprintln!("{error}"),
            }
            ExitCode::FAILURE
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Hand {
    as_in: PathBuf,
    strips: BTreeMap<String, StripSettings>,
}

fn text(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
}

fn set_in(file: &Path) -> Result<Set, Box<dyn Error>> {
    let set = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(Set::read(&set).map_err(|error| format!("{}: {error}", file.display()))?)
}

fn by_hand(file: &Path) -> Result<BTreeMap<String, ByHand>, Box<dyn Error>> {
    let tracks: BTreeMap<String, Hand> = toml::from_str(&text(file)?)?;
    let read = tracks.into_iter().map(|(address, hand)| {
        let as_in = set_in(&file.with_file_name(&hand.as_in))?;
        let strips = hand.strips;
        Ok((address, ByHand { as_in, strips }))
    });
    read.collect()
}

fn run(
    set: &Path,
    site: &Path,
    left_out: &Path,
    hand: Option<&Path>,
) -> Result<String, Box<dyn Error>> {
    let site = Site::parse(&text(site)?)?;
    let left_out: BTreeMap<String, String> = toml::from_str(&text(left_out)?)?;
    let by_hand = hand.map(by_hand).transpose()?.unwrap_or_default();
    let set = set_in(set)?;
    let settings = import(&set, &site, &left_out, &by_hand)?;
    let heard = heard(&set);
    for (address, reason) in &left_out {
        let ways = heard.get(address).map(|ways| ways.join(", "));
        match ways.filter(|ways| !ways.is_empty()) {
            Some(ways) => eprintln!("left out: {address}: {reason}. In this copy {ways}"),
            None => eprintln!("left out: {address}: {reason}"),
        }
    }
    Ok(serde_json::to_string_pretty(&settings)?)
}
