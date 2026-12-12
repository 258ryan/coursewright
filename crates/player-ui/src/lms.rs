//! The player's connection to an LMS, when it runs inside one: through a
//! SCORM API, or an xAPI Learning Record Store (see `crate::xapi`).
//!
//! The LMS offers a SCORM API object (`API` for 1.2, `API_1484_11` for
//! 2004) on a window above the player's, or on the window that opened it.
//! It is reached through reflection (`Reflect::get`, `Function::call`):
//! script text is never evaluated, which the security policy forbids. What
//! is reported, and the resume format, are in [`scormcraft_player::lms`].

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{Function, Reflect};
use scormcraft_player::lms::{self, Api, Progress};
use scormcraft_core::schema::Course;
use scormcraft_player::PlayerState;
use web_sys::wasm_bindgen::closure::Closure;
use web_sys::wasm_bindgen::{JsCast, JsValue};

/// How many windows up to look, as the SCORM standard's search does.
const MAX_DEPTH: usize = 500;

use crate::xapi::{Link, XapiStart};

/// A live session with an LMS.
#[derive(Clone)]
pub struct Lms {
    backend: Backend,
    started_ms: f64,
    finished: Rc<Cell<bool>>,
}

#[derive(Clone)]
enum Backend {
    Scorm { api: Api, object: JsValue },
    Xapi(Rc<Link>),
}

fn now_ms() -> f64 {
    scormcraft_platform::now_ms()
}

/// Where the learner was, from an earlier launch.
#[derive(Clone, Default)]
pub struct Resume {
    pub state: Option<PlayerState>,
    /// The slide id the LMS has as the learner's location.
    pub location: Option<String>,
}

impl Lms {
    /// Find the LMS's API and start a session, or `None` when the player
    /// is not inside an LMS (or the LMS refuses).
    pub fn connect() -> Option<Lms> {
        let window = web_sys::window()?;
        let (api, object) = find_in(&window).or_else(|| {
            let opener = window.opener().ok()?.dyn_into::<web_sys::Window>().ok()?;
            find_in(&opener)
        })?;
        let lms = Lms { backend: Backend::Scorm { api, object }, started_ms: now_ms(), finished: Rc::new(Cell::new(false)) };
        let [init, ..] = lms::api_calls(api);
        if lms.call(init, &[""]).as_deref() != Some("true") {
            web_sys::console::warn_1(&"scormcraft: the LMS refused to start the session".into());
            return None;
        }
        Some(lms)
    }

    /// A session with the LRS an xAPI launch named, and where the learner was.
    pub fn from_xapi(start: XapiStart, course: Arc<Course>) -> (Lms, Resume) {
        let state = start.saved_state().and_then(lms::decode_state);
        let link = Link::open(start, course);
        let lms = Lms { backend: Backend::Xapi(link), started_ms: now_ms(), finished: Rc::new(Cell::new(false)) };
        (lms, Resume { state, location: None })
    }

    /// How many characters of resume data the LMS keeps.
    pub fn suspend_limit(&self) -> usize {
        match &self.backend {
            Backend::Scorm { api, .. } => api.suspend_limit(),
            Backend::Xapi(_) => scormcraft_player::xapi::STATE_LIMIT,
        }
    }

    /// Milliseconds since the session started.
    pub fn session_ms(&self) -> f64 {
        (now_ms() - self.started_ms).max(0.0)
    }

    /// What the LMS kept from the last launch. (An xAPI session reads it
    /// before the player starts: see [`Lms::from_xapi`].)
    pub fn resume(&self) -> Resume {
        let Backend::Scorm { api, .. } = &self.backend else { return Resume::default() };
        let (location, suspend) = lms::resume_elements(*api);
        let [_, _, get, ..] = lms::api_calls(*api);
        let read = |element: &str| self.call(get, &[element]).filter(|v| !v.is_empty());
        Resume { state: read(suspend).and_then(|text| lms::decode_state(&text)), location: read(location) }
    }

    /// Tell the LMS where the learner stands, and save it.
    pub fn report(&self, progress: &Progress) {
        if self.finished.get() {
            return;
        }
        match &self.backend {
            Backend::Scorm { api, .. } => {
                let [_, _, _, set, commit] = lms::api_calls(*api);
                for (element, value) in lms::cmi_values(*api, progress) {
                    if self.call(set, &[element, &value]).as_deref() != Some("true") {
                        web_sys::console::warn_1(&format!("scormcraft: the LMS did not accept {element}").into());
                    }
                }
                self.call(commit, &[""]);
            }
            Backend::Xapi(link) => link.report(progress),
        }
    }

    /// A question was answered and graded: record it. `text` resolves the
    /// course's localized strings.
    pub fn answered(&self, question: &scormcraft_core::schema::Question, answer: &scormcraft_player::Answer, grade: &scormcraft_player::Grade, attempts: u32, text: &dyn Fn(&scormcraft_core::schema::LocalizedString) -> String) {
        if self.finished.get() {
            return;
        }
        match &self.backend {
            Backend::Scorm { api, .. } => {
                let [_, _, get, set, commit] = lms::api_calls(*api);
                // An LMS that keeps no interactions has no count to give.
                let Some(n) = self.call(get, &["cmi.interactions._count"]).and_then(|n| if n.is_empty() { Some(0) } else { n.parse().ok() }) else { return };
                let now = String::from(js_sys::Date::new_0().to_iso_string());
                // 2004 takes at most two decimals of a second.
                let now = format!("{}Z", now.get(..19).unwrap_or(&now));
                for (element, value) in lms::interaction_values(*api, n, question, answer, grade, text, &now) {
                    if self.call(set, &[&element, &value]).as_deref() != Some("true") {
                        web_sys::console::warn_1(&format!("scormcraft: the LMS did not accept {element}").into());
                    }
                }
                self.call(commit, &[""]);
            }
            Backend::Xapi(link) => link.answered(question, answer, grade, attempts),
        }
    }

    /// Report one last time and end the session. Later calls do nothing.
    pub fn finish(&self, progress: &Progress) {
        if self.finished.get() {
            return;
        }
        match &self.backend {
            Backend::Scorm { api, .. } => {
                self.report(progress);
                self.finished.set(true);
                let [_, finish, ..] = lms::api_calls(*api);
                self.call(finish, &[""]);
            }
            Backend::Xapi(link) => {
                self.finished.set(true);
                link.finish(progress);
            }
        }
    }

    /// Call a SCORM API function with string arguments; its string result.
    fn call(&self, name: &str, args: &[&str]) -> Option<String> {
        let Backend::Scorm { object, .. } = &self.backend else { return None };
        let function = Reflect::get(object, &name.into()).ok()?.dyn_into::<Function>().ok()?;
        let result = match args {
            [a] => function.call1(object, &(*a).into()),
            [a, b] => function.call2(object, &(*a).into(), &(*b).into()),
            _ => function.call0(object),
        };
        result.ok()?.as_string()
    }
}

/// Look for the API on `start` and each window above it. A window of
/// another origin can't be read, so it is passed over.
fn find_in(start: &web_sys::Window) -> Option<(Api, JsValue)> {
    let mut window = start.clone();
    for _ in 0..MAX_DEPTH {
        for api in [Api::Scorm2004, Api::Scorm12] {
            if let Ok(found) = Reflect::get(&window, &lms::api_object(api).into()) {
                if found.is_object() {
                    return Some((api, found));
                }
            }
        }
        let parent = window.parent().ok().flatten()?;
        if js_sys::Object::is(&parent, &window) {
            return None;
        }
        window = parent;
    }
    None
}

/// Run `f` when the page is going away.
pub fn on_exit(f: impl Fn() + 'static) {
    let Some(window) = web_sys::window() else { return };
    let f = Rc::new(f);
    for event in ["pagehide", "unload"] {
        let f = f.clone();
        let handler = Closure::<dyn FnMut()>::new(move || f());
        let _ = window.add_event_listener_with_callback(event, handler.as_ref().unchecked_ref());
        // Lives as long as the page.
        handler.forget();
    }
}
