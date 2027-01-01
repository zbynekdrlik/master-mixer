//! Which plug-ins of a chain are heard.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use astack_host::Keeper;

/// Switches the plug-ins of one chain. A process that is just started again answers only
/// then, so a thread waits for it: neither another chain does nor whoever switches.
pub(crate) struct Switches {
    chain: Arc<Chain>,
    /// The thread ends with this.
    places: Option<Sender<usize>>,
    thread: Option<JoinHandle<()>>,
}

struct Chain {
    name: String,
    keeper: Arc<Keeper>,
    /// Of each plug-in, how it is to be.
    on: Mutex<Vec<bool>>,
    ends: AtomicBool,
}

impl Chain {
    fn on(&self) -> MutexGuard<'_, Vec<bool>> {
        self.on.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where none is on, the chain is heard as if there were none: should the process be
    /// late or end, nobody hears that, and the sound is not turned down for it.
    fn pass(&self) {
        let is_any = self.on().contains(&true);
        if self.keeper.is_on() != is_any {
            self.keeper.set_on(is_any, 0);
        }
    }

    fn switch(&self, place: usize) {
        // What was wanted in between is over.
        let Some(on) = self.on().get(place).copied() else {
            return;
        };
        if let Err(error) = self.keeper.set_plugin_on(place, on) {
            tracing::error!(chain = self.name, place, %error, "it was not switched");
        }
        self.pass();
    }
}

impl Switches {
    /// `on` is how the chain was started.
    pub fn new(name: String, keeper: &Arc<Keeper>, on: Vec<bool>) -> std::io::Result<Self> {
        let chain = Arc::new(Chain {
            name,
            keeper: Arc::clone(keeper),
            on: Mutex::new(on),
            ends: AtomicBool::new(false),
        });
        chain.pass();
        let (places, asked) = mpsc::channel();
        let of = Arc::clone(&chain);
        let thread = std::thread::Builder::new().name("switches".into());
        let thread = thread.spawn(move || {
            for place in asked {
                if of.ends.load(Ordering::Relaxed) {
                    return;
                }
                of.switch(place);
            }
        })?;
        Ok(Self {
            chain,
            places: Some(places),
            thread: Some(thread),
        })
    }

    /// `false` when it is not there.
    pub fn switch(&self, place: usize, on: bool) -> bool {
        let mut all = self.chain.on();
        let Some(is) = all.get_mut(place) else {
            return false;
        };
        *is = on;
        let is_none = !all.contains(&true);
        drop(all);
        if is_none {
            // At once, whatever its process does.
            self.chain.pass();
        }
        (self.places.as_ref()).is_some_and(|places| places.send(place).is_ok())
    }

    /// Nothing is switched any more.
    pub fn end(&mut self) {
        self.chain.ends.store(true, Ordering::Relaxed);
        self.places = None;
    }

    /// Whether one is being switched still.
    pub fn is_busy(&self) -> bool {
        (self.thread.as_ref()).is_some_and(|thread| !thread.is_finished())
    }
}
