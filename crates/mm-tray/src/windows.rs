//! The icon and its menu. What it shows is worked out in the library.

use std::error::Error;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use mm_state::Status;
use mm_tray::{FILE, Place, SIZE, View, Watch, picture, switch};
use wstack_tray::{Ended, Line, Picture, Shown, Tray, ask, copy, end, open, own_address};

/// The mixer's icon in the taskbar
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// The mixer's folder: its port is there, and the logs
    #[arg(long, required_unless_present = "end")]
    root: Option<PathBuf>,
    /// Has the icon that is there end, as an installation does
    #[arg(long)]
    end: bool,
}

/// Another icon of this name ends the one that is there.
const NAME: &str = "master-mixer-tray";

pub fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let logs = arguments.root.as_ref().map(|root| root.join("logs"));
    let Ok(_log) = wstack_log::start("tray", env!("CARGO_PKG_VERSION"), logs.as_deref(), "info")
    else {
        return ExitCode::FAILURE;
    };
    let ended = match arguments.root.filter(|_| !arguments.end) {
        Some(root) => run(&root).map(|ended| tracing::info!(?ended, "the icon is gone")),
        None => end(NAME).map(|_| ()).map_err(Into::into),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "the icon");
            ExitCode::FAILURE
        }
    }
}

fn run(root: &Path) -> Result<Ended, Box<dyn Error>> {
    let place = Place::parse(&std::fs::read_to_string(root.join(FILE))?)?;
    let status = place.status();
    let mut watch = Watch::default();
    let first = shown(Watch::first(), None);
    let look = move || {
        let status = ask(&status).ok();
        shown(watch.view(status.as_ref()), status.as_ref())
    };
    let ended = Tray::new(NAME, first)
        .click(Do::Open)
        .run(look, move |what| {
            match what {
                Do::Open => open(&place.here()),
                Do::Copy => copy(&place.everywhere(own_address())),
                Do::Switch(on) => match place.switch(on) {
                    Ok(()) => tracing::info!(on, "switched"),
                    Err(error) => tracing::error!(%error, on, "it is not switched"),
                },
                Do::End => return ControlFlow::Break(()),
            }
            ControlFlow::Continue(())
        })?;
    Ok(ended)
}

/// What a line of the menu does.
#[derive(Clone, PartialEq)]
enum Do {
    Open,
    Copy,
    Switch(bool),
    End,
}

fn shown(now: View, status: Option<&Status>) -> Shown<Do> {
    let switch = match switch(status) {
        Some(switch) => {
            let sure = Line::Does(switch.sure.into(), Do::Switch(switch.on));
            Line::More(switch.words.into(), vec![sure])
        }
        None => Line::Text("Zapnúť ani vypnúť sa teraz nedá".into()),
    };
    Shown {
        picture: Picture::draw(SIZE, |x, y| picture(now.light, x, y)),
        over: now.line.clone(),
        menu: vec![
            Line::Text(now.line),
            Line::Gap,
            Line::Does("Otvoriť stránku mixera".into(), Do::Open),
            Line::Does("Skopírovať jej adresu".into(), Do::Copy),
            switch,
            Line::Gap,
            Line::Does("Skryť ikonu (mixer beží ďalej)".into(), Do::End),
        ],
    }
}
