//! The slide voiceover: one audio element kept in step with the engine's
//! slide clock. The clock is the authority. Pause, resume, replay and seek
//! move the audio, and a browser that refuses to play it (autoplay policy)
//! never stalls the slide: a "Play narration" control appears instead.

use dioxus::prelude::*;
use scormcraft_core::Id;

/// The audio element: the page's own in the browser, one the Mac app's
/// window keeps (`crate::native::Audio`).
#[cfg(target_arch = "wasm32")]
type AudioEl = web_sys::HtmlAudioElement;
#[cfg(not(target_arch = "wasm32"))]
type AudioEl = crate::native::Audio;

fn new_audio(url: &str) -> Option<AudioEl> {
    #[cfg(target_arch = "wasm32")]
    return web_sys::HtmlAudioElement::new_with_src(url).ok().inspect(in_page);
    #[cfg(not(target_arch = "wasm32"))]
    return crate::native::Audio::new(url);
}

/// Put the element in the page, where [`crate::voices`] can hear it.
#[cfg(target_arch = "wasm32")]
pub(crate) fn in_page(el: &web_sys::HtmlAudioElement) {
    if let Some(body) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.body()) {
        let _ = body.append_child(el);
    }
}

/// How far the audio may stray from the slide clock before it is moved.
/// In the Mac app the window's audio starts about 0.3 s late and stalls
/// for about 0.1 s after each seek, so a tighter bound there makes every
/// seek cause the next one: a stutter several times a second.
#[cfg(target_arch = "wasm32")]
const DRIFT_S: f64 = 0.3;
#[cfg(not(target_arch = "wasm32"))]
const DRIFT_S: f64 = 0.75;

/// What the engine wants from the voiceover right now.
pub struct Want {
    pub slide: Id,
    /// The recording to play, if the slide has one.
    pub url: Option<String>,
    pub autoplay: bool,
    /// Whether the slide clock is running.
    pub running: bool,
    pub at_ms: f64,
    /// The learner's playback speed and volume (0 to 1).
    pub rate: f64,
    pub volume: f64,
}

struct Track {
    slide: Id,
    url: String,
    el: AudioEl,
    /// Whether the voiceover should play: autoplay is on, or the learner asked.
    wanted: bool,
    /// `play()` was called and has not been seen to take.
    asked: bool,
    /// The browser refused to play it.
    blocked: bool,
}

/// The audio element for the current slide, if it has a voiceover.
#[derive(Clone, Copy)]
pub struct Narration {
    track: Signal<Option<Track>>,
    /// Whether to offer "Play narration".
    pub prompt: Signal<bool>,
}

impl Narration {
    pub fn new() -> Self {
        Self { track: Signal::new(None), prompt: Signal::new(false) }
    }

    /// Bring the audio in line with `want`. Called on every engine step.
    pub fn sync(mut self, want: Want) {
        crate::voices::install();
        let stale = self.track.peek().as_ref().is_some_and(|t| t.slide != want.slide || Some(&t.url) != want.url.as_ref());
        if stale {
            self.stop();
        }
        if self.track.peek().is_none() {
            let Some(url) = want.url else { return };
            // A failure to build the element leaves the slide silent.
            let Some(el) = new_audio(&url) else { return };
            self.track.set(Some(Track { slide: want.slide, url, el, wanted: want.autoplay, asked: false, blocked: false }));
        }
        let mut guard = self.track.write();
        let Some(t) = guard.as_mut() else { return };
        if (t.el.playback_rate() - want.rate).abs() > f64::EPSILON {
            t.el.set_playback_rate(want.rate);
        }
        if (t.el.volume() - want.volume).abs() > f64::EPSILON {
            t.el.set_volume(want.volume.clamp(0.0, 1.0));
        }
        let state = Playback {
            running: want.running && t.wanted,
            paused: t.el.paused(),
            ended: t.el.ended(),
            current_s: t.el.current_time(),
            target_s: want.at_ms / 1000.0,
            asked: t.asked,
            blocked: t.blocked,
        };
        for act in plan(&state) {
            match act {
                Act::Pause => {
                    let _ = t.el.pause();
                    t.asked = false;
                }
                Act::Seek(s) => {
                    t.el.set_current_time(s);
                    t.asked = false;
                }
                // A refusal rejects the promise; the next step sees the
                // element still paused.
                Act::Play => {
                    let _ = t.el.play();
                    t.asked = true;
                }
                Act::Block => t.blocked = true,
            }
        }
        let prompt = t.blocked || !t.wanted;
        drop(guard);
        if *self.prompt.peek() != prompt {
            self.prompt.set(prompt);
        }
    }

    /// The learner asked for the narration, which counts as the gesture a
    /// browser wants before it plays sound.
    pub fn play_now(mut self, at_ms: f64) {
        if let Some(t) = self.track.write().as_mut() {
            t.wanted = true;
            t.blocked = false;
            t.el.set_current_time(at_ms / 1000.0);
            let _ = t.el.play();
            t.asked = true;
        }
        self.prompt.set(false);
    }

    /// Silence the slide's voiceover, on leaving it.
    pub fn stop(mut self) {
        if let Some(t) = self.track.write().take() {
            let _ = t.el.pause();
            #[cfg(target_arch = "wasm32")]
            t.el.remove();
        }
        self.prompt.set(false);
    }
}

/// What the audio element looks like, for [`plan`].
struct Playback {
    /// The clock is running and the voiceover is wanted.
    running: bool,
    paused: bool,
    ended: bool,
    current_s: f64,
    target_s: f64,
    asked: bool,
    blocked: bool,
}

#[derive(Debug, PartialEq)]
enum Act {
    Pause,
    Seek(f64),
    Play,
    Block,
}

/// The steps that bring the audio to where the clock is.
fn plan(p: &Playback) -> Vec<Act> {
    if !p.running {
        return if p.paused { vec![] } else { vec![Act::Pause] };
    }
    let mut acts = Vec::new();
    // A recording that finished before the clock is left alone.
    let finished = p.ended && p.current_s <= p.target_s + DRIFT_S;
    let seek = !finished && (p.current_s - p.target_s).abs() > DRIFT_S;
    if seek {
        acts.push(Act::Seek(p.target_s));
    }
    // Seeking an ended element restarts it.
    let ended = p.ended && !seek;
    let asked = p.asked && !seek;
    if p.paused && !ended && !p.blocked {
        // Still paused after play() was called: the browser said no.
        acts.push(if asked { Act::Block } else { Act::Play });
    }
    acts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(current_s: f64, target_s: f64) -> Playback {
        Playback { running: true, paused: false, ended: false, current_s, target_s, asked: false, blocked: false }
    }

    #[test]
    fn in_step_does_nothing() {
        assert_eq!(plan(&at(2.0, 2.1)), []);
    }

    #[test]
    fn a_stopped_clock_pauses_the_audio_once() {
        let p = Playback { running: false, ..at(2.0, 2.0) };
        assert_eq!(plan(&p), [Act::Pause]);
        assert_eq!(plan(&Playback { paused: true, ..p }), []);
    }

    #[test]
    fn resuming_plays_again() {
        let p = Playback { paused: true, ..at(2.0, 2.0) };
        assert_eq!(plan(&p), [Act::Play]);
    }

    #[test]
    fn a_seek_or_replay_moves_the_audio() {
        assert_eq!(plan(&at(8.0, 0.0)), [Act::Seek(0.0)]);
        assert_eq!(plan(&at(1.0, 5.0)), [Act::Seek(5.0)]);
    }

    #[test]
    fn replay_after_the_end_restarts_it() {
        let p = Playback { paused: true, ended: true, asked: true, ..at(9.0, 0.0) };
        assert_eq!(plan(&p), [Act::Seek(0.0), Act::Play]);
    }

    #[test]
    fn a_recording_that_ended_early_stays_ended() {
        let p = Playback { paused: true, ended: true, ..at(9.0, 12.0) };
        assert_eq!(plan(&p), []);
    }

    #[test]
    fn a_refused_play_is_blocked_once() {
        let p = Playback { paused: true, asked: true, ..at(0.0, 0.05) };
        assert_eq!(plan(&p), [Act::Block]);
        assert_eq!(plan(&Playback { blocked: true, ..p }), []);
    }
}
