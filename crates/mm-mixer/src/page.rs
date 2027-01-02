//! The mixer's own page, and the door through which it follows the state.

use std::borrow::Cow;

use aide::axum::ApiRouter;
use aide::openapi::Info;
use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mm_state::{Now, Seen, Status};
use rust_embed::RustEmbed;
use tokio::sync::{broadcast, mpsc, watch};
use wstack_state::{Change, Door, Link, Watch};

/// The page as Trunk builds it. A mixer that is built without it serves everything else.
#[derive(RustEmbed)]
#[folder = "../mm-page/dist"]
#[allow_missing = true]
struct Built;

/// The page has a name there, and nobody else gives names in it out.
pub const DOMAINS: &[&str] = &["newlevel.media"];

/// More than a page misses while it is asleep, and it asks for the whole state then.
const MISSED: usize = 16;

pub fn file(request: &Request) -> Response {
    let files = |name: &str| -> Option<Cow<'static, [u8]>> { Some(Built::get(name)?.data) };
    let nothing = || StatusCode::NOT_FOUND.into_response();
    wstack_page::answer(files, request).unwrap_or_else(nothing)
}

/// Everybody in the network may read it, as `/api/status`. Has to be called inside of tokio.
pub fn door(status: watch::Receiver<Status>) -> Router {
    let (link, requests) = Link::new();
    tokio::spawn(tell(status, requests));
    let door = Door::new(link).domains(DOMAINS);
    door.router(Info::default(), ApiRouter::new(), Router::new())
}

/// Ends with the mixer, or with the door.
async fn tell(
    mut status: watch::Receiver<Status>,
    mut requests: mpsc::Receiver<wstack_state::Request<Seen>>,
) {
    use wstack_state::Request;

    let changes = broadcast::Sender::new(MISSED);
    let mut now = Now {
        rev: 0,
        status: status.borrow_and_update().clone(),
    };
    loop {
        tokio::select! {
            request = requests.recv() => match request {
                Some(Request::Watch { reply }) => {
                    let state = now.clone();
                    let changes = changes.subscribe();
                    // Whoever asked may have gone.
                    let _ = reply.send(Watch { state, changes });
                }
                Some(Request::Command { command, .. }) => match command {},
                Some(Request::Told { told, .. }) => match told {},
                Some(Request::Ask { ask, .. }) => match ask {},
                None => return,
            },
            changed = status.changed() => {
                if changed.is_err() {
                    return;
                }
                now.status = status.borrow_and_update().clone();
                now.rev += 1;
                let Ok(status) = serde_json::to_value(&now.status) else {
                    return tracing::error!("the state is no JSON");
                };
                let set = [("status".to_owned(), status)].into_iter().collect();
                // Nobody may look.
                let _ = changes.send(Change { rev: now.rev, at_ms: None, set });
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test may fail this way"
)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use axum::body::{Body, to_bytes};
    use tokio::time::timeout;
    use wstack_state::{Follower, Heard};

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    fn status() -> Status {
        Status {
            version: "0.0.0".into(),
            on: true,
            plays: false,
            because: None,
            passed_by: BTreeSet::new(),
            unasked: BTreeSet::new(),
            unset: BTreeSet::new(),
            unsaved: None,
            unused_network: None,
            settings: mm_state::Begun::default(),
            crashes: 0,
            counts: None,
        }
    }

    /// A page that came late has it as one that was there from the beginning.
    #[tokio::test]
    async fn whoever_looks_hears_of_every_change() {
        let mixer = watch::Sender::new(status());
        let (link, requests) = Link::<Seen>::new();
        let tells = tokio::spawn(tell(mixer.subscribe(), requests));
        let mut early = link.watch().await.unwrap();
        assert_eq!(
            early.state,
            Now {
                rev: 0,
                status: status()
            }
        );
        mixer.send_modify(|status| status.plays = true);
        let change = timeout(LONG, early.changes.recv()).await.unwrap().unwrap();
        assert_eq!(change.rev, 1);
        let late = link.watch().await.unwrap().state;
        assert!(late.rev == 1 && late.status.plays);
        // As the page takes them in.
        let mut follower = Follower::<Seen>::default();
        let state = serde_json::json!({ "type": "state", "state": early.state });
        let Ok(Heard::State(_)) = follower.hear(&state.to_string()) else {
            panic!("the state is not taken")
        };
        let mut change = serde_json::to_value(change).unwrap();
        change["type"] = "change".into();
        let Ok(Heard::State(now)) = follower.hear(&change.to_string()) else {
            panic!("the change is not taken")
        };
        assert_eq!(*now, late);
        // It ends with the mixer.
        drop(mixer);
        timeout(LONG, tells).await.unwrap().unwrap();
        assert!(link.watch().await.is_err());
    }

    #[tokio::test]
    async fn a_file_of_the_page_is_given_and_nothing_else() {
        let ask = |path: &str| {
            let asked = Request::builder().uri(path);
            file(&asked.body(Body::empty()).unwrap())
        };
        // That one is wstack's, so it is there when the page was not built.
        let loader = ask("/wstack-load.js");
        assert_eq!(loader.status(), StatusCode::OK);
        let loader = to_bytes(loader.into_body(), usize::MAX).await.unwrap();
        assert!(!loader.is_empty());
        assert_eq!(ask("/no-such-file").status(), StatusCode::NOT_FOUND);
    }
}
