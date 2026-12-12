//! One sound at a time. A slide can hold a voiceover and several clips that
//! all start by themselves; played together none can be followed. A clip
//! that starts on its own waits for the one already speaking, and one the
//! learner starts stops the others.
//!
//! Every audio and video element in the page is watched, the voiceover and
//! a trigger's one-off sounds included, so they must be in the document.

/// The same rules for the app's window, where the page is driven by script.
#[cfg(not(target_arch = "wasm32"))]
pub fn install() {
    crate::native::one_voice();
}

#[cfg(target_arch = "wasm32")]
pub fn install() {
    use std::cell::Cell;
    use web_sys::wasm_bindgen::{closure::Closure, JsCast};

    thread_local!(static INSTALLED: Cell<bool> = const { Cell::new(false) });
    if INSTALLED.replace(true) {
        return;
    }
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let play = Closure::<dyn FnMut(web_sys::Event)>::new(|e: web_sys::Event| {
        let Some(m) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlMediaElement>().ok()) else { return };
        if m.muted() {
            return;
        }
        // The slide on its way out is only there to be seen.
        if m.closest(".scormcraft-leaving").ok().flatten().is_some() {
            let _ = m.pause();
            return;
        }
        // Started by the learner (or by the course, not as it appeared).
        let chosen = m.has_attribute("data-queued") || !m.autoplay() || m.has_attribute("data-heard");
        let _ = m.remove_attribute("data-queued");
        if let Some(other) = media().into_iter().find(|o| *o != m && !o.muted() && !o.paused() && !o.ended()) {
            if !chosen {
                wait(&m);
                return;
            }
            // The voiceover does not throw away a clip that had just begun.
            if other.autoplay() && !m.autoplay() {
                wait(&other);
            } else {
                let _ = other.pause();
            }
        }
        let _ = m.set_attribute("data-heard", "1");
    });
    let ended = Closure::<dyn FnMut(web_sys::Event)>::new(|_| {
        if let Some(next) = media().into_iter().find(|m| m.has_attribute("data-queued")) {
            let _ = next.play();
        }
    });
    let _ = doc.add_event_listener_with_callback_and_bool("play", play.as_ref().unchecked_ref(), true);
    let _ = doc.add_event_listener_with_callback_and_bool("ended", ended.as_ref().unchecked_ref(), true);
    play.forget();
    ended.forget();
}

#[cfg(target_arch = "wasm32")]
fn media() -> Vec<web_sys::HtmlMediaElement> {
    use web_sys::wasm_bindgen::JsCast;
    let Some(list) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.query_selector_all("audio, video").ok()) else { return Vec::new() };
    (0..list.length()).filter_map(|i| list.get(i)?.dyn_into().ok()).collect()
}

#[cfg(target_arch = "wasm32")]
fn wait(m: &web_sys::HtmlMediaElement) {
    let _ = m.pause();
    let _ = m.set_attribute("data-queued", "1");
}
