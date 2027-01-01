//! The thread that has the card.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;

use dstack_asio::{Device, MakeProcess, Runner, Status};
use mm_site::Site;

use crate::clock::Clock;
use crate::hall::{Cables, Hall, Home};
use crate::wire::Card;

/// The card, until it is dropped.
pub(crate) struct Played {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl Played {
    /// Opens the card, again and again until it stands.
    pub fn start(card: Card, site: &Site, cables: Cables, home: Home) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (told, status) = mpsc::channel();
        let until = Arc::clone(&stop);
        let site = site.clone();
        let thread = std::thread::Builder::new().name("card".into());
        // A device lives and ends on the thread that made it.
        let thread = thread.spawn(move || {
            let channels = cables.channels.clone();
            let (rate, block) = (site.rate, site.block);
            let make: MakeProcess =
                Box::new(move |opened| Ok(Box::new(Hall::leave(&home, &cables, &site, opened)?)));
            match card {
                Card::Asio(driver) => play(asio(), &driver, channels, make, (&told, &until)),
                Card::Clock { hears } => {
                    let clock = Clock::new(rate, block, hears);
                    play(clock, "clock", channels, make, (&told, &until));
                }
            }
        })?;
        Ok(Self {
            stop,
            status: status.recv().map_err(io::Error::other)?,
            thread: Some(thread),
        })
    }

    pub fn status(&self) -> Status {
        (self.status.lock().unwrap_or_else(PoisonError::into_inner)).clone()
    }
}

fn play(
    device: impl Device,
    driver: &str,
    channels: dstack_asio::Channels,
    make: MakeProcess,
    (told, until): (&mpsc::Sender<Arc<Mutex<Status>>>, &AtomicBool),
) {
    let runner = Runner::new(device, driver, channels, make);
    // Who asked waits for it.
    let _ = told.send(runner.status());
    runner.run(until);
}

#[cfg(windows)]
fn asio() -> impl Device {
    dstack_asio::win::WinDevice::new()
}

#[cfg(not(windows))]
fn asio() -> impl Device {
    dstack_asio::Unsupported
}

impl Drop for Played {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
