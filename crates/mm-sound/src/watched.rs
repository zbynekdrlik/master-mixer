//! A driver may stay in a call for ever, and then its thread tells nothing any more.
//! So somebody else can see in which call it is, and since when.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dstack_asio::{Channels, Device, DeviceEvents, Engine, Opened, Reason, Started};

/// The call in which a driver is.
#[derive(Clone, Default)]
pub(crate) struct Call(Arc<Mutex<Option<(&'static str, Instant)>>>);

impl Call {
    /// The call that takes so long already.
    pub fn hangs(&self, long: Duration) -> Option<&'static str> {
        let (name, since) = (*self.0.lock().unwrap_or_else(PoisonError::into_inner))?;
        (since.elapsed() >= long).then_some(name)
    }

    fn is(&self, call: Option<&'static str>) {
        let call = call.map(|name| (name, Instant::now()));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = call;
    }
}

pub(crate) struct Watched<D> {
    pub device: D,
    pub call: Call,
}

impl<D: Device> Watched<D> {
    fn in_call<T>(&mut self, name: &'static str, call: impl FnOnce(&mut D) -> T) -> T {
        self.call.is(Some(name));
        let answer = call(&mut self.device);
        self.call.is(None);
        answer
    }
}

impl<D: Device> Device for Watched<D> {
    fn open(&mut self, driver: &str, channels: &Channels) -> Result<Opened, Reason> {
        self.in_call("open", |device| device.open(driver, channels))
    }

    fn start(&mut self, engine: Engine) -> Result<Started, Reason> {
        self.in_call("start", |device| device.start(engine))
    }

    fn poll(&mut self) -> DeviceEvents {
        self.in_call("poll", D::poll)
    }

    fn consumed_frames(&self) -> u64 {
        self.device.consumed_frames()
    }

    fn latencies(&self) -> Started {
        self.device.latencies()
    }

    fn close(&mut self) {
        self.in_call("close", D::close);
    }
}
