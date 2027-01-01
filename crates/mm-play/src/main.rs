//! Plays files through the mixer and writes what the hall would hear, one file
//! for each channel of the card. It is the mixer of the hall with its plug-ins,
//! only that it waits for them as long as they need.
//!
//! It fails when a single block went past the plug-ins or came out of a device
//! broken, so that nothing is compared with a sound that is not the mixer's.

#![deny(clippy::indexing_slicing)]

mod files;
mod hosted;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use mm_mix::{Mixer, Plan};
use mm_settings::Settings;
use mm_site::{Site, Tap};

use files::{Recorded, Written};
use hosted::Plugins;

/// A block that is not there by then never comes.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// The set-up file
    #[arg(long)]
    set_up: PathBuf,
    /// The settings, as mm-import writes them
    #[arg(long)]
    settings: PathBuf,
    /// Where a plug-in is installed, by the name it has in the set-up file
    #[arg(long = "plugin", value_name = "NAME=FILE", value_parser = pair)]
    plugins: Vec<(String, PathBuf)>,
    /// The sound of a strip: a WAV file with as many channels as it has
    #[arg(long = "in", value_name = "STRIP=FILE", value_parser = pair, required = true)]
    inputs: Vec<(String, PathBuf)>,
    /// Writes the sound of this place too, as voice@after-fader
    #[arg(long = "at", value_name = "PLACE")]
    places: Vec<Tap>,
    /// So many seconds more than the longest file
    #[arg(long, default_value_t = 1)]
    tail: u32,
    /// A folder that is not there yet
    to: PathBuf,
}

fn pair(words: &str) -> Result<(String, PathBuf), String> {
    let (name, file) = words.split_once('=').ok_or("there is no = in it")?;
    Ok((name.to_owned(), file.into()))
}

fn main() -> ExitCode {
    // The process of a chain of plug-ins is this program once more.
    if let Some(code) = astack_host::run_if_helper() {
        return code;
    }
    match run(&Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn text(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
}

fn run(args: &Args) -> Result<(), Box<dyn Error>> {
    let site = Site::parse(&text(&args.set_up)?)?;
    let settings: Settings = serde_json::from_str(&text(&args.settings)?)?;
    let mut inputs = Vec::new();
    for (strip, file) in &args.inputs {
        inputs.push((strip, Recorded::open(file, strip, &site)?));
    }
    let plan = Plan::new(&site, &settings, &args.places)?;
    let (chains, plugins) = hosted::open(&plan.chains(), &args.plugins, &site)?;
    let mut mixer = plan.build(chains)?;

    std::fs::create_dir(&args.to).map_err(|error| format!("{}: {error}", args.to.display()))?;
    let mut written = Written::create(&args.to, &mixer, &args.places, site.rate)?;
    let longest = inputs.iter().map(|(_, file)| file.frames()).max();
    let frames = longest.unwrap_or(0) + u64::from(args.tail) * u64::from(site.rate);
    let blocks = frames.div_ceil(site.block as u64);
    for block in 0..blocks {
        for (strip, file) in &mut inputs {
            let strip = mixer.strip(strip).ok_or("no such strip")?;
            file.read(mixer.engine.input(strip, site.block))?;
        }
        let start = block * site.block as u64;
        (mixer.engine).process(start, site.block, &[Instant::now() + PATIENCE]);
        written.write(&mixer.engine, site.block)?;
    }
    written.finish()?;
    check(&mixer, &plugins, blocks)
}

/// Whether what was written is what the mixer makes of the files.
fn check(mixer: &Mixer, plugins: &Plugins, blocks: u64) -> Result<(), Box<dyn Error>> {
    let mut problems = plugins.problems(blocks);
    let broken = mixer.broken().into_iter();
    problems.extend(broken.map(|(name, blocks)| format!("{name}: {blocks} blocks were no sound")));
    if problems.is_empty() {
        println!("{blocks} blocks, and every one went through all plug-ins");
        return Ok(());
    }
    Err(problems.join("\n").into())
}
