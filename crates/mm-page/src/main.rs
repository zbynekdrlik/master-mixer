//! The mixer's own page: whether it plays, what is not as it should be, and its version.
//! It is read and not operated; strips and their values are at the surfaces.

use std::sync::Arc;

use leptos::prelude::*;
use leptos::wasm_bindgen::JsValue;
use mm_state::words::{How, meaning, numbers, wrong};
use mm_state::{DOOR, Now, Seen, Status};
use wstack_state::page::{Notice, Page, Remote};

/// It sends no command, so there is no answer to put into words.
fn nothing(_: Notice<'_, Seen>) -> String {
    String::new()
}

#[component]
fn Whole() -> impl IntoView {
    wstack_look::page::look();
    let remote = Remote::<Seen>::start_at(
        DOOR,
        Page {
            client: concat!("page ", env!("CARGO_PKG_VERSION")).into(),
            version: env!("CARGO_PKG_VERSION"),
            status: "/api/status",
            words: nothing,
        },
    );
    let now = move || remote.state.get();
    view! {
        <main>
            <header>
                <h1>"master-mixer"</h1>
                <span aria-label="Verzia">
                    {move || now().map(|now| format!("v{}", now.status.version))}
                </span>
            </header>
            {move || {
                // What was true before is not shown as if it were now.
                if remote.is_away.get() {
                    return view! { <Away /> }.into_any();
                }
                match now() {
                    Some(now) => view! { <Is now /> }.into_any(),
                    None => view! { <p>"Pýtam sa mixera…"</p> }.into_any(),
                }
            }}
        </main>
    }
}

#[component]
fn Away() -> impl IntoView {
    view! {
        <section class="state away" role="status">
            <p>"Mixer neodpovedá"</p>
            <p>
                "Nebeží, alebo sa k nemu táto stránka nedostane. Keď odpovie, stránka sa obnoví sama."
            </p>
        </section>
    }
}

#[component]
fn Is(now: Arc<Now>) -> impl IntoView {
    let status: &Status = &now.status;
    let (class, head) = match How::of(status) {
        How::Plays => ("plays", "Mixer hrá"),
        How::Silent => ("silent", "Mixer nehrá"),
        How::Ends => ("ends", "Mixer sa vypína"),
        How::Off => ("off", "Mixer je vypnutý"),
        How::Stuck => ("stuck", "Mixer sa nevypol celkom"),
    };
    let wrong = wrong(status);
    let is_wrong = !wrong.is_empty();
    let numbers = numbers(status);
    let has_numbers = !numbers.is_empty();
    let begun = status.settings.clone();
    view! {
        <section class=format!("state {class}") role="status">
            <p>{head}</p>
            <p>{meaning(status).into_owned()}</p>
        </section>
        <Show when=move || is_wrong>
            <section aria-label="Čo nie je v poriadku">
                <h2>"Čo nie je v poriadku"</h2>
                <ul>{wrong.iter().map(|said| view! { <li>{said.clone()}</li> }).collect_view()}</ul>
            </section>
        </Show>
        <Show when=move || has_numbers>
            <section aria-label="Zvuková karta">
                <h2>"Zvuková karta"</h2>
                <dl>
                    {numbers
                        .iter()
                        .map(|(name, number)| {
                            view! {
                                <dt>{*name}</dt>
                                <dd>{number.to_string()}</dd>
                            }
                        })
                        .collect_view()}
                </dl>
            </section>
        </Show>
        <section aria-label="Nastavenia, s ktorými začal">
            <h2>"Nastavenia, s ktorými začal"</h2>
            <dl>
                <dt>"Súbor"</dt>
                <dd>{begun.file}</dd>
                <dt>"Zapísaný"</dt>
                <dd>{here(&begun.written)}</dd>
            </dl>
        </section>
    }
}

/// A time as whoever looks has it on the wall.
fn here(written: &str) -> String {
    let date = js_sys::Date::new(&written.into());
    let words = date.to_locale_string("sk-SK", &JsValue::UNDEFINED);
    words.into()
}

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(Whole);
}
