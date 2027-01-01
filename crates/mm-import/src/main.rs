//! `mm-import <copy.als> <set-up.toml> <left-out.toml>` prints the settings that
//! are in the copy of the set, or all that keeps it from being taken over.
//!
//! The third file has the tracks that nothing takes the place of, each with the
//! reason: `"tracks 7" = "the reverb comes later"`.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mm_import::{ImportError, heard, import};
use mm_set::Set;
use mm_site::{Site, SiteError};

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [set, site, left_out] = &files[..] else {
        eprintln!("mm-import <copy.als> <set-up.toml> <left-out.toml>");
        return ExitCode::from(2);
    };
    match run(set, site, left_out) {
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

fn run(set: &Path, site: &Path, left_out: &Path) -> Result<String, Box<dyn Error>> {
    let text = |file: &Path| {
        std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
    };
    let site = Site::parse(&text(site)?)?;
    let left_out: BTreeMap<String, String> = toml::from_str(&text(left_out)?)?;
    let set = std::fs::read(set).map_err(|error| format!("{}: {error}", set.display()))?;
    let set = Set::read(&set)?;
    let settings = import(&set, &site, &left_out)?;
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
