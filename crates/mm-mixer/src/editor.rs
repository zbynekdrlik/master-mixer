//! The windows of the plug-ins, for a surface that shows one elsewhere and works it: it is
//! opened here, and the surface is told which window it is. One is open at a time, and only
//! as long as somebody says that it is still wanted.

use std::fmt::Display;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use astack_host::HostError;
use astack_window::{Area, Window, WindowError};
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mm_plugins::Editor;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::serve::gone;
use crate::server::Event;

/// So long a window stays when nobody says that it is still wanted.
const STAYS: Duration = Duration::from_secs(10);

/// Which plug-in.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Which {
    pub strip: String,
    pub device: String,
}

/// Why there is no window.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NoWindow {
    #[error("strip {} has no plug-in {}", .0.strip, .0.device)]
    Unknown(Which),
    #[error("the plug-ins are not loaded")]
    NotLoaded,
    #[error("its window is not open any more")]
    Closed,
    #[error("{0}")]
    Host(#[from] HostError),
}

impl IntoResponse for NoWindow {
    fn into_response(self) -> Response {
        let code = match self {
            Self::Unknown(_) => StatusCode::NOT_FOUND,
            Self::Closed => StatusCode::GONE,
            Self::NotLoaded | Self::Host(_) => StatusCode::SERVICE_UNAVAILABLE,
        };
        (code, self.to_string()).into_response()
    }
}

/// What is to become of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Want {
    Open,
    /// It is still wanted, if it is the one that is open.
    Keep,
    Close,
}

/// A window on the desktop of this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Shown {
    /// Windows gives that of a closed one to another, so the process counts too.
    handle: u64,
    process: u32,
}

impl From<Window> for Shown {
    fn from(Window { handle, process }: Window) -> Self {
        Self { handle, process }
    }
}

type Answer = Result<Option<Shown>, NoWindow>;

struct Ask<T> {
    of: T,
    want: Want,
    answer: oneshot::Sender<Answer>,
}

/// The way to the windows.
#[derive(Clone)]
pub(crate) struct Windows {
    events: Sender<Event>,
    asks: Sender<Ask<Editor>>,
}

impl Windows {
    /// Opening one takes seconds. Only other windows wait for it: the end of the program
    /// does not.
    pub fn new(events: Sender<Event>) -> Self {
        let (asks, asked) = mpsc::channel();
        let is_open = |window: &Window| is_there(&window.area());
        std::thread::spawn(move || attend(&asked, STAYS, Editor::open, Editor::close, is_open));
        Self { events, asks }
    }

    pub async fn work(&self, which: Which, want: Want) -> Response {
        let (to, found) = oneshot::channel();
        // Without a server its answer never comes, which is an answer too.
        let _ = self.events.send(Event::Editor(which, to));
        let of = match found.await {
            Ok(Ok(editor)) => editor,
            Ok(Err(why)) => return why.into_response(),
            Err(_) => return gone(),
        };
        let (answer, done) = oneshot::channel();
        // As above.
        let _ = self.asks.send(Ask { of, want, answer });
        match done.await {
            Ok(Ok(window)) => Json(window).into_response(),
            Ok(Err(why)) => why.into_response(),
            // It broke down, and is in the log.
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
}

/// This asks the desktop and not the plug-in, which does not answer while it has a dialog
/// open, and would be ended for that.
fn is_there(looked: &Result<Area, WindowError>) -> bool {
    !matches!(looked, Err(WindowError::Gone))
}

struct Opened<T> {
    of: T,
    window: Window,
    /// It is closed then.
    until: Instant,
}

/// Does what is asked, one after the other, so that there are never two windows. One that
/// nobody wanted for so long is closed.
fn attend<T: PartialEq + Display>(
    asks: &Receiver<Ask<T>>,
    stays: Duration,
    open: impl Fn(&T) -> Result<Window, HostError>,
    close: impl Fn(&T) -> Result<(), HostError>,
    is_open: impl Fn(&Window) -> bool,
) {
    let end = |Opened { of, window, .. }: &Opened<T>, why| {
        // When it is gone, its plug-ins may just be loading, and would answer only then.
        if !is_open(window) {
            return Ok(());
        }
        let closed = close(of);
        match &closed {
            Ok(()) => tracing::info!(%of, why, "the window of a plug-in is closed"),
            Err(error) => tracing::warn!(%of, why, %error, "no window is closed"),
        }
        closed
    };
    let mut opened: Option<Opened<T>> = None;
    loop {
        let next = match &opened {
            Some(is) => asks.recv_timeout(is.until.saturating_duration_since(Instant::now())),
            None => asks.recv().map_err(RecvTimeoutError::from),
        };
        let Ask { of, want, answer } = match next {
            Ok(ask) => ask,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(last) = opened.take() {
                    drop(end(&last, "nobody wants it any more"));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if want == Want::Open && answer.is_closed() {
            tracing::info!(%of, "whoever wanted its window is gone");
            continue;
        }
        // It is put back when it stays.
        let same = opened.take_if(|is| is.of == of);
        let same = same.filter(|same| is_open(&same.window));
        let shown = match (want, same) {
            (Want::Open | Want::Keep, Some(same)) => {
                let shown = same.window.into();
                let until = Instant::now() + stays;
                opened = Some(Opened { until, ..same });
                Ok(Some(shown))
            }
            (Want::Keep, None) => Err(NoWindow::Closed),
            (Want::Open, None) => {
                if let Some(other) = opened.take() {
                    drop(end(&other, "another one is wanted"));
                }
                match open(&of) {
                    Ok(window) => {
                        tracing::info!(%of, ?window, "the window of a plug-in is opened");
                        let until = Instant::now() + stays;
                        opened = Some(Opened { of, window, until });
                        Ok(Some(window.into()))
                    }
                    Err(error) => {
                        tracing::warn!(%of, %error, "no window is opened");
                        Err(error.into())
                    }
                }
            }
            (Want::Close, Some(same)) => end(&same, "somebody closes it")
                .map(|()| None)
                .map_err(NoWindow::from),
            (Want::Close, None) => Ok(None),
        };
        // Who asked may be gone.
        drop(answer.send(shown));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    /// What is on a desktop, and what the plug-ins were asked for. 0 has no window.
    #[derive(Default)]
    struct Desktop {
        open: Vec<u64>,
        asked: Vec<(u64, &'static str)>,
    }

    struct Surface {
        asks: Sender<Ask<u64>>,
        desktop: Arc<Mutex<Desktop>>,
    }

    impl Surface {
        fn new(stays: Duration) -> Self {
            let (asks, asked) = mpsc::channel();
            let desktop = Arc::<Mutex<Desktop>>::default();
            let there = Arc::clone(&desktop);
            let open = move |of: &u64| {
                let mut there = there.lock().unwrap();
                there.asked.push((*of, "open"));
                if *of == 0 {
                    return Err(HostError::Down);
                }
                there.open.push(*of);
                assert_eq!(there.open.len(), 1, "one at a time");
                let (handle, process) = (*of, 1);
                Ok(Window { handle, process })
            };
            let there = Arc::clone(&desktop);
            let close = move |of: &u64| {
                let mut there = there.lock().unwrap();
                there.asked.push((*of, "close"));
                there.open.retain(|open| open != of);
                Ok(())
            };
            let there = Arc::clone(&desktop);
            let is_open =
                move |window: &Window| there.lock().unwrap().open.contains(&window.handle);
            std::thread::spawn(move || attend(&asked, stays, open, close, is_open));
            Self { asks, desktop }
        }

        /// The window that it is told, 0 for none, or why there is none.
        fn ask(&self, of: u64, want: Want) -> Result<u64, String> {
            let (answer, done) = oneshot::channel();
            self.asks.send(Ask { of, want, answer }).unwrap();
            let shown = done.blocking_recv().unwrap();
            shown
                .map(|window| window.map_or(0, |window| window.handle))
                .map_err(|why| why.to_string())
        }

        /// Somebody closes them all at the computer.
        fn clear(&self) {
            self.desktop.lock().unwrap().open.clear();
        }

        fn is_any_open(&self) -> bool {
            !self.desktop.lock().unwrap().open.is_empty()
        }

        fn asked(&self) -> Vec<(u64, &'static str)> {
            std::mem::take(&mut self.desktop.lock().unwrap().asked)
        }
    }

    #[test]
    fn one_window_is_open_at_a_time() {
        let surface = Surface::new(LONG);
        let closed = Err(NoWindow::Closed.to_string());
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Close), Ok(0));
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        assert_eq!(surface.asked(), [(1, "open"), (1, "close"), (2, "open")]);
        // Who had the first one is told, and does not touch the second one.
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Close), Ok(0));
        assert_eq!(surface.ask(2, Want::Keep), Ok(2));
        // The plug-in is not asked for what the desktop knows: it may have a dialog open.
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        assert_eq!(surface.asked(), []);
        assert_eq!(surface.ask(2, Want::Close), Ok(0));
        assert_eq!(surface.ask(2, Want::Keep), closed);
        assert_eq!(surface.asked(), [(2, "close")]);
        // One without a window takes the place of the other all the same.
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        let down = Err(HostError::Down.to_string());
        assert_eq!(surface.ask(0, Want::Open), down);
        assert_eq!(surface.ask(0, Want::Keep), closed);
        assert_eq!(surface.ask(1, Want::Keep), closed);
        assert_eq!(surface.asked(), [(1, "open"), (1, "close"), (0, "open")]);
    }

    #[test]
    fn one_that_is_gone_is_asked_for_nothing() {
        let surface = Surface::new(LONG);
        let closed = Err(NoWindow::Closed.to_string());
        for (want, told, asked) in [
            (Want::Keep, closed.clone(), vec![]),
            (Want::Close, Ok(0), vec![]),
            (Want::Open, Ok(1), vec![(1, "open")]),
        ] {
            assert_eq!(surface.ask(1, Want::Open), Ok(1));
            surface.asked();
            surface.clear();
            assert_eq!(surface.ask(1, want), told, "{want:?}");
            assert_eq!(surface.asked(), asked, "{want:?}");
        }
        // Another one does not wait for it either.
        surface.clear();
        assert_eq!(surface.ask(2, Want::Open), Ok(2));
        assert_eq!(surface.asked(), [(2, "open")]);
    }

    #[test]
    fn nothing_is_opened_for_somebody_who_is_gone() {
        let surface = Surface::new(LONG);
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        let (answer, _) = oneshot::channel();
        let (of, want) = (2, Want::Open);
        surface.asks.send(Ask { of, want, answer }).unwrap();
        assert_eq!(surface.ask(1, Want::Keep), Ok(1));
        assert_eq!(surface.asked(), [(1, "open")]);
    }

    #[test]
    fn a_window_that_nobody_wants_any_more_is_closed() {
        let stays = Duration::from_secs(3);
        let surface = Surface::new(stays);
        assert_eq!(surface.ask(1, Want::Open), Ok(1));
        let opened = Instant::now();
        while opened.elapsed() < stays + stays / 4 {
            assert_eq!(surface.ask(1, Want::Keep), Ok(1));
            std::thread::sleep(stays / 100);
        }
        let last = Instant::now();
        assert_eq!(surface.ask(1, Want::Keep), Ok(1));
        while surface.is_any_open() {
            assert!(last.elapsed() < LONG, "it stays");
            std::thread::sleep(stays / 100);
        }
        assert!(last.elapsed() >= stays, "{:?}", last.elapsed());
        assert_eq!(surface.asked(), [(1, "open"), (1, "close")]);
        assert!(surface.ask(1, Want::Keep).is_err());
    }

    #[test]
    fn a_window_that_is_minimised_is_there() {
        for (looked, is) in [
            (Ok(Area::default()), true),
            (Err(WindowError::Minimised), true),
            (Err(WindowError::Gone), false),
        ] {
            assert_eq!(is_there(&looked), is, "{looked:?}");
        }
    }
}
