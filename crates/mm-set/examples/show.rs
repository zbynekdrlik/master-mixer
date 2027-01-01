//! Shows what is in a copy of a set: `cargo run -p mm-set --example show -- copy.als`.
//! What it prints is site data and stays out of tickets.

use std::error::Error;

use mm_set::{Device, Kind, Set};

fn level(db: Option<f64>) -> String {
    db.map_or_else(|| "silent".to_owned(), |db| format!("{db:.1} dB"))
}

fn show(devices: &[Device], depth: usize) {
    for device in devices {
        let space = "  ".repeat(depth);
        let on = if device.on { "on " } else { "off" };
        let second = device.second_input.as_deref().unwrap_or("-");
        println!(
            "{space}{on} {} {:?} second input {second}",
            device.what(),
            device.label
        );
        match &device.kind {
            Kind::Plugin(plugin) => println!("{space}    state of {} bytes", plugin.state.len()),
            Kind::Own { values, .. } => println!("{space}    {} values", values.len()),
            Kind::Rack(chains) => {
                for chain in chains {
                    let on = if chain.on { "on " } else { "off" };
                    println!("{space}  {on} {:?} {}", chain.name, level(chain.level_db));
                    show(&chain.devices, depth + 2);
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("which copy of a set? show <file.als>")?;
    let set = Set::read(&std::fs::read(path)?)?;
    println!("{}, {} tracks", set.creator, set.tracks.len());
    for track in &set.tracks {
        println!(
            "\n{} {:?}{}{}{} {} pan {} from {} to {}",
            track.id,
            track.name,
            if track.is_return { " return" } else { "" },
            if track.muted { " muted" } else { "" },
            if track.automated { " AUTOMATED" } else { "" },
            level(track.fader_db),
            track.pan,
            track.input.as_deref().unwrap_or("-"),
            track.output.as_deref().unwrap_or("-"),
        );
        show(&track.devices, 1);
    }
    Ok(())
}
