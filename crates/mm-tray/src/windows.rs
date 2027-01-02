//! The icon and its menu. What it shows is worked out in the library.

use std::error::Error;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use mm_state::Status;
use mm_tray::{FILE, Place, SIZE, picture, view};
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
    let ended = Tray::new(NAME, shown(None)).click(Do::Open).run(
        move || shown(ask(&status).ok().as_ref()),
        move |what| {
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
        },
    )?;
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

fn shown(status: Option<&Status>) -> Shown<Do> {
    let now = view(status);
    // In a menu of its own: one click too many must not silence the hall.
    let switch = match status.map(|status| status.on) {
        Some(true) => Line::More(
            "Vypnúť mixer".into(),
            vec![Line::Does("Áno, hala stíchne".into(), Do::Switch(false))],
        ),
        Some(false) => Line::More(
            "Zapnúť mixer".into(),
            vec![Line::Does(
                "Áno, master Ableton je zatvorený".into(),
                Do::Switch(true),
            )],
        ),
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
            Line::Does("Skryť ikonu (mixer hrá ďalej)".into(), Do::End),
        ],
    }
}
