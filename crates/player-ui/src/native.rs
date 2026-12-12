//! The Mac app's side of what the player asks of its page: focus, media,
//! links. The browser build does these through web-sys (see `focus`,
//! `narration`, `app`); here they go to the helpers the app installs in its
//! windows (`window.scormcraft`, from the studio's `desktop/dom.js`).

use std::cell::RefCell;
use std::rc::Rc;

use scormcraft_platform::{eval, js_str, run};

/// One sound at a time, for the app's window (the rules are in `voices`).
pub fn one_voice() {
    run(
        "if (!window.__scormcraftVoices) { window.__scormcraftVoices = true;
         const all = () => [...document.querySelectorAll('audio, video')];
         const wait = m => { m.pause(); m.dataset.queued = '1'; };
         document.addEventListener('play', e => {
           const m = e.target; if (m.muted) return;
           if (m.closest('.scormcraft-leaving')) return m.pause();
           const chosen = m.dataset.queued || !m.autoplay || m.dataset.heard;
           delete m.dataset.queued;
           const other = all().find(o => o !== m && !o.muted && !o.paused && !o.ended);
           if (other) {
             if (!chosen) return wait(m);
             if (other.autoplay && !m.autoplay) wait(other); else other.pause();
           }
           m.dataset.heard = '1';
         }, true);
         document.addEventListener('ended', () => {
           const next = all().find(m => m.dataset.queued);
           if (next) next.play().catch(() => {});
         }, true); }",
    );
}

/// Where focus was, kept by the window until it goes back.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusToken(String);

fn next(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    format!("{prefix}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Remember the element in focus now.
pub fn active() -> Option<FocusToken> {
    let token = next("player-focus");
    run(&format!("scormcraft.remember({})", js_str(&token)));
    Some(FocusToken(token))
}

/// Focus what `token` remembered, after the render under way.
pub fn focus_later(token: FocusToken) {
    run(&format!("setTimeout(() => scormcraft.restore({}), 0)", js_str(&token.0)));
}

/// Focus the element `id` after the render under way.
pub fn focus_id_later(id: &str) {
    run(&format!("setTimeout(() => {{ const el = document.getElementById({}); if (el) el.focus(); }}, 0)", js_str(id)));
}

/// Focus the first control inside `id` (or `id`), and keep Tab inside it.
pub fn focus_first(id: &str, focusable: &str) {
    run(&format!(
        "const r = document.getElementById({0}); if (r) {{ (r.querySelector({1}) || r).focus(); scormcraft.trap({0}); }}",
        js_str(id),
        js_str(focusable)
    ));
}

pub fn scroll_into_view(id: &str) {
    run(&format!("const el = document.getElementById({}); if (el) el.scrollIntoView({{ block: 'nearest' }});", js_str(id)));
}

pub fn focus_selector(selector: &str) {
    run(&format!("scormcraft.focusSelector({})", js_str(selector)));
}

/// Play a sound once.
pub fn play_audio(url: &str) {
    run(&format!("const a = new Audio({}); document.body.appendChild(a); a.addEventListener('ended', () => setTimeout(() => a.remove(), 0)); a.play().catch(() => {{}});", js_str(url)));
}

/// Open a link in the user's browser: the app's window hands any web
/// address it is sent to over to the browser and stays where it is.
pub fn open_url(url: &str) {
    run(&format!("location.href = {};", js_str(url)));
}

/// Play or pause the video or audio inside a block.
pub fn media(block: &str, play: bool) {
    let sel = format!("[data-id=\"{block}\"] video, [data-id=\"{block}\"] audio");
    let call = if play { "play().catch(() => {})" } else { "pause()" };
    run(&format!("const m = document.querySelector({}); if (m) m.{call};", js_str(&sel)));
}

/// Pause the video or audio inside a block and rewind it.
pub fn stop_media(block: &str) {
    let sel = format!("[data-id=\"{block}\"] video, [data-id=\"{block}\"] audio");
    run(&format!("const m = document.querySelector({}); if (m) {{ m.pause(); m.currentTime = 0; }}", js_str(&sel)));
}

/// Set the volume and speed of the slide's video and audio.
pub fn media_levels(volume: f64, speed: f64) {
    run(&format!("for (const m of document.querySelectorAll('.scormcraft-stage video, .scormcraft-stage audio')) {{ m.volume = {volume}; m.playbackRate = {speed}; }}"));
}

/// An audio element in the window, driven from Rust. What it is doing
/// (paused, ended, where) is mirrored here from the window a few times a
/// second, and set straight away by what Rust asks of it. Between readings a
/// playing element's position runs on with the clock, so the narration's
/// drift check sees where it is, not where it was up to 200 ms ago (which
/// it would "correct" with a seek, again and again).
pub struct Audio {
    key: String,
    state: Rc<RefCell<AudioState>>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct AudioState {
    paused: bool,
    ended: bool,
    time: f64,
    rate: f64,
    volume: f64,
    #[serde(default)]
    gone: bool,
    /// When `time` was true (`scormcraft_platform::now_ms`): a playing element
    /// has moved on since, by the time passed at its rate.
    #[serde(skip)]
    at: f64,
    /// Bumped by every command, so a reading taken before one doesn't undo it.
    #[serde(skip)]
    commands: u64,
}

impl AudioState {
    fn time_now(&self) -> f64 {
        if self.paused || self.ended {
            self.time
        } else {
            self.time + (scormcraft_platform::now_ms() - self.at).max(0.0) / 1000.0 * self.rate
        }
    }

    /// Note a command: what it set is true from now.
    fn command(&mut self) {
        self.time = self.time_now();
        self.at = scormcraft_platform::now_ms();
        self.commands += 1;
    }
}

impl Audio {
    pub fn new(url: &str) -> Option<Audio> {
        let key = next("audio");
        run(&format!(
            "window.__scormcraftAudio = window.__scormcraftAudio || {{}}; const a = new Audio({}); a.preload = 'auto'; document.body.appendChild(a); window.__scormcraftAudio[{}] = a;",
            js_str(url),
            js_str(&key)
        ));
        let state = Rc::new(RefCell::new(AudioState { paused: true, rate: 1.0, volume: 1.0, at: scormcraft_platform::now_ms(), ..AudioState::default() }));
        let weak = Rc::downgrade(&state);
        let watch = key.clone();
        dioxus::core::spawn_forever(async move {
            let script = format!(
                "const a = (window.__scormcraftAudio || {{}})[{}]; return a ? {{ paused: a.paused, ended: a.ended, time: a.currentTime, rate: a.playbackRate, volume: a.volume }} : {{ paused: true, ended: false, time: 0, rate: 1, volume: 1, gone: true }};",
                js_str(&watch)
            );
            loop {
                scormcraft_platform::sleep(200).await;
                let Some(state) = weak.upgrade() else { break };
                let asked_at = scormcraft_platform::now_ms();
                let commands = state.borrow().commands;
                drop(state);
                let Some(now) = eval::<AudioState>(&script).await else { continue };
                if now.gone {
                    break;
                }
                let Some(state) = weak.upgrade() else { break };
                let mut st = state.borrow_mut();
                // A command sent while the window answered wins over the answer.
                if st.commands == commands {
                    *st = AudioState { at: asked_at, commands, ..now };
                }
            }
        });
        Some(Audio { key, state })
    }

    fn call(&self, js: &str) {
        run(&format!("const a = (window.__scormcraftAudio || {{}})[{}]; if (a) {{ {js} }}", js_str(&self.key)));
    }

    /// Start playing. Whether the window allows it shows in [`Audio::paused`]
    /// a moment later; the result is for the browser's signature.
    pub fn play(&self) -> Result<(), std::convert::Infallible> {
        {
            let mut st = self.state.borrow_mut();
            st.command();
            st.paused = false;
        }
        self.call("a.play().catch(() => {});");
        Ok(())
    }

    pub fn pause(&self) -> Result<(), std::convert::Infallible> {
        {
            let mut st = self.state.borrow_mut();
            st.command();
            st.paused = true;
        }
        self.call("a.pause();");
        Ok(())
    }

    pub fn paused(&self) -> bool {
        self.state.borrow().paused
    }

    pub fn ended(&self) -> bool {
        self.state.borrow().ended
    }

    pub fn current_time(&self) -> f64 {
        self.state.borrow().time_now()
    }

    pub fn set_current_time(&self, s: f64) {
        {
            let mut st = self.state.borrow_mut();
            st.command();
            st.time = s;
            st.ended = false;
        }
        self.call(&format!("a.currentTime = {s};"));
    }

    pub fn playback_rate(&self) -> f64 {
        self.state.borrow().rate
    }

    pub fn set_playback_rate(&self, r: f64) {
        {
            let mut st = self.state.borrow_mut();
            st.command();
            st.rate = r;
        }
        self.call(&format!("a.playbackRate = {r};"));
    }

    pub fn volume(&self) -> f64 {
        self.state.borrow().volume
    }

    pub fn set_volume(&self, v: f64) {
        self.state.borrow_mut().volume = v;
        self.call(&format!("a.volume = {v};"));
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        run(&format!(
            "const w = window.__scormcraftAudio || {{}}; const a = w[{0}]; if (a) {{ a.pause(); a.remove(); a.removeAttribute('src'); delete w[{0}]; }}",
            js_str(&self.key)
        ));
    }
}
