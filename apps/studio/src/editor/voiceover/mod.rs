//! The Voiceover window: the current slide's narration as a waveform you can
//! play, highlight and subtitle. The recording is uploaded, or generated
//! from a script by the server's speech engine (Kokoro), which times the
//! subtitles itself.
//!
//! Open it with [`Ui::voiceover`]. Everything it changes is an ordinary,
//! undoable edit of the slide's `audio`, in the course's own language.

mod audio;
mod model;
mod peaks;
mod source;
mod subtitles;
mod waveform;

use dioxus::prelude::*;
use scormcraft_core::schema::{CaptionCue, SlideAudio};
use scormcraft_core::{Id, LocaleKey, MediaSrc};

use self::audio::Narration;
use self::peaks::Peaks;
use super::actions::patch_slide;
use super::icons::Icon;
use super::ui::Ui;
use super::Doc;
use crate::i18n::tr;

/// How often the playhead follows the recording while it plays, in ms.
const TICK_MS: u32 = 33;

/// Zoom limits and the width the waveform fits a recording to, in px.
const MIN_PPS: f64 = 20.0;
const MAX_PPS: f64 = 400.0;
const FIT_PX: f64 = 900.0;

/// The window's shared state.
#[derive(Clone, Copy)]
struct Vo {
    locale: Signal<LocaleKey>,
    /// The levels of the recording at `decoded`, once read.
    peaks: Signal<Option<Result<Peaks, String>>>,
    decoded: Signal<Option<String>>,
    narration: Signal<Option<Narration>>,
    /// The playhead, in ms into the recording.
    time: Signal<f64>,
    playing: Signal<bool>,
    /// Where playing a cue or selection stops, in ms.
    stop_at: Signal<Option<f64>>,
    /// The highlighted range, in ms, not yet a subtitle.
    selection: Signal<Option<(f64, f64)>>,
    chosen: Signal<Option<Id>>,
    /// Zoom, in px per second.
    pps: Signal<f64>,
    /// The script Kokoro reads, and subtitles are fitted from.
    script: Signal<String>,
    busy: Signal<Option<&'static str>>,
    error: Signal<Option<String>>,
}

impl Vo {
    fn play(mut self, from: f64, until: Option<f64>) {
        let Some(n) = self.narration.peek().clone() else { return };
        n.play_from(from);
        self.time.set(from);
        self.stop_at.set(until);
        self.playing.set(true);
    }

    fn pause(mut self) {
        if let Some(n) = self.narration.peek().as_ref() {
            n.pause();
        }
        self.playing.set(false);
        self.stop_at.set(None);
    }

    fn toggle(self) {
        if *self.playing.peek() {
            self.pause();
        } else {
            let at = *self.time.peek();
            match *self.selection.peek() {
                Some((a, b)) if at < a || at >= b => self.play(a, Some(b)),
                Some((_, b)) => self.play(at, Some(b)),
                None => self.play(at, None),
            }
        }
    }

    fn seek(mut self, ms: f64) {
        if let Some(n) = self.narration.peek().as_ref() {
            n.seek(ms);
        }
        self.time.set(ms);
    }

    fn fail(mut self, msg: impl Into<String>) {
        self.error.set(Some(msg.into()));
    }
}

/// The recording for `locale`, else any.
fn recording(audio: &SlideAudio, locale: &LocaleKey) -> Option<MediaSrc> {
    audio.src.get(locale).or_else(|| audio.src.values().next()).cloned()
}

fn media_url(doc: Doc, src: &MediaSrc) -> String {
    format!("{}/{src}", crate::api::media_base(&doc.tenant.peek()))
}

/// Change the slide's voiceover. Edits to the same `field` merge into one
/// undo step until the document is sealed.
fn edit_audio(doc: Doc, field: &str, f: impl FnOnce(&mut Option<SlideAudio>)) {
    patch_slide(doc, &format!("voiceover:{field}"), |s| f(&mut s.base.audio));
}

/// Change the subtitles in `locale`.
fn edit_cues(doc: Doc, locale: &LocaleKey, field: &str, f: impl FnOnce(&mut Vec<CaptionCue>)) {
    edit_audio(doc, field, |audio| {
        let Some(a) = audio else { return };
        let cues = a.captions.entry(locale.clone()).or_default();
        f(cues);
        if cues.is_empty() {
            a.captions.remove(locale);
        }
    });
}

/// The zoom that fits `duration_ms` into the window.
fn fit_pps(duration_ms: f64) -> f64 {
    if duration_ms <= 0.0 {
        return 100.0;
    }
    (FIT_PX / (duration_ms / 1000.0)).clamp(MIN_PPS, MAX_PPS)
}

#[component]
pub fn VoiceoverDialog() -> Element {
    let ui = use_context::<Ui>();
    if !(ui.voiceover)() {
        return rsx! {};
    }
    rsx! { VoiceoverWindow {} }
}

#[component]
fn VoiceoverWindow() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let course_locale = doc.course.peek().metadata.language.clone();
    let initial_script = use_hook(|| {
        let slide = doc.current_slide();
        let generated = slide.as_ref().and_then(|s| s.base.audio.as_ref()).and_then(|a| a.generated.get(&course_locale).map(|g| g.text.clone()));
        generated.or_else(|| slide.and_then(|s| s.base.notes).map(|n| strip_tags(&n))).unwrap_or_default()
    });
    let vo = use_context_provider(|| Vo {
        locale: Signal::new(course_locale),
        peaks: Signal::new(None),
        decoded: Signal::new(None),
        narration: Signal::new(None),
        time: Signal::new(0.0),
        playing: Signal::new(false),
        stop_at: Signal::new(None),
        selection: Signal::new(None),
        chosen: Signal::new(None),
        pps: Signal::new(100.0),
        script: Signal::new(initial_script),
        busy: Signal::new(None),
        error: Signal::new(None),
    });

    let slide = doc.current_slide();
    let audio = slide.as_ref().and_then(|s| s.base.audio.clone());
    let locale = (vo.locale)();
    let src = audio.as_ref().and_then(|a| recording(a, &locale));
    let url = src.as_ref().map(|s| media_url(doc, s));

    // Load the recording whenever it changes, and stop the old one.
    let wanted = url.clone();
    use_effect(use_reactive!(|wanted| {
        let mut vo = vo;
        let current = vo.narration.peek().as_ref().map(|n| n.url().to_owned());
        if current == wanted {
            return;
        }
        vo.pause();
        vo.selection.set(None);
        vo.time.set(0.0);
        vo.narration.set(wanted.as_deref().and_then(Narration::new));
        let Some(url) = wanted else {
            vo.peaks.set(None);
            vo.decoded.set(None);
            return;
        };
        if vo.decoded.peek().as_deref() == Some(url.as_str()) {
            return;
        }
        vo.peaks.set(None);
        spawn(async move {
            let peaks = audio::fetch_and_decode(&url).await;
            if let Ok(p) = &peaks {
                vo.pps.set(fit_pps(p.duration_ms()));
            }
            vo.peaks.set(Some(peaks));
            vo.decoded.set(Some(url));
        });
    }));

    // The playhead follows the recording, and stops at the end of a cue.
    use_future(move || async move {
        let mut vo = vo;
        loop {
            scormcraft_platform::sleep(TICK_MS).await;
            if !*vo.playing.peek() {
                continue;
            }
            let Some(n) = vo.narration.peek().clone() else { continue };
            let t = n.time();
            let stop = *vo.stop_at.peek();
            if stop.is_some_and(|s| t >= s) || !n.playing() {
                n.pause();
                vo.playing.set(false);
                vo.stop_at.set(None);
                vo.time.set(stop.map_or(t, |s| s.min(t)));
            } else {
                vo.time.set(t);
            }
        }
    });

    // Stop playing when the window closes.
    use_drop(move || {
        if let Some(n) = vo.narration.peek().as_ref() {
            n.pause();
        }
    });

    let dom_id = use_hook(|| crate::editor::a11y::next_id("voiceover"));
    crate::editor::a11y::use_return_focus();
    let close = move |_| {
        vo.pause();
        ui.voiceover.set(false);
        doc.seal();
    };
    let duration = audio.as_ref().and_then(|a| a.duration_ms).or_else(|| match &*vo.peaks.read() {
        Some(Ok(p)) => Some(p.duration_ms()),
        _ => None,
    });
    let cues = audio.as_ref().and_then(|a| a.captions.get(&locale).cloned()).unwrap_or_default();
    let title = slide.as_ref().map(|s| s.base.name.clone()).unwrap_or_default();

    rsx! {
        div { class: "dialog-backdrop", onclick: close,
            div {
                id: "{dom_id}",
                class: "dialog vo-dialog",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": tr("Voiceover"),
                tabindex: "-1",
                onmounted: {
                    let dom_id = dom_id.clone();
                    move |e| {
                        crate::editor::a11y::trap_focus(&dom_id);
                        spawn(async move { let _ = e.set_focus(true).await; });
                    }
                },
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e| {
                    e.stop_propagation();
                    if e.key() == Key::Escape {
                        vo.pause();
                        ui.voiceover.set(false);
                        doc.seal();
                    }
                },
                div { class: "props-head",
                    span { class: "dialog-title",
                        {tr("Voiceover")}
                        span { class: "vo-title-slide", "{title}" }
                    }
                    button { r#type: "button", class: "tool", title: tr("Close"), "aria-label": tr("Close"), onclick: close,
                        Icon { name: "close", size: 18 }
                    }
                }
                div { class: "vo-body",
                    source::Source { audio: audio.clone() }
                    if let Some(msg) = (vo.error)() {
                        div { class: "vo-error", role: "alert",
                            Icon { name: "warning", size: 16 }
                            span { "{msg}" }
                            button { r#type: "button", class: "tool", "aria-label": tr("Dismiss"), onclick: move |_| { let mut e = vo.error; e.set(None) }, Icon { name: "close", size: 14 } }
                        }
                    }
                    match (src.is_some(), &*vo.peaks.read()) {
                        (false, _) => rsx! {
                            div { class: "vo-empty",
                                Icon { name: "mic", size: 28 }
                                p { {tr("This slide has no voiceover yet.")} }
                                small {
                                    if audio::CAN_RECORD { {tr("Record with your microphone, or upload a file. Then highlight parts of the waveform to make subtitles.")} }
                                    else { {tr("Upload a recording, or write a script and generate one with Kokoro. Then highlight parts of the waveform to make subtitles.")} }
                                }
                            }
                        },
                        (true, None) => rsx! { div { class: "vo-loading", {tr("Reading the recording…")} } },
                        (true, Some(Err(e))) => rsx! { div { class: "vo-empty", Icon { name: "warning", size: 24 } p { "{e}" } } },
                        (true, Some(Ok(peaks))) => rsx! {
                            waveform::Waveform { peaks: peaks.clone(), cues: cues.clone(), duration: duration.unwrap_or(peaks.duration_ms()) }
                            subtitles::Subtitles { cues: cues.clone(), duration: duration.unwrap_or(peaks.duration_ms()), peaks: peaks.clone() }
                        },
                    }
                }
            }
        }
    }
}

/// Slide notes may hold markup; the script is plain text.
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in html.replace("</p>", "\n").replace("<br>", "\n").chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&#39;", "'").replace("&quot;", "\"").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_become_a_plain_script() {
        assert_eq!(strip_tags("<p>Hello &amp; welcome.</p><p>Next <b>part</b>.</p>"), "Hello & welcome.\nNext part.");
        assert_eq!(strip_tags("plain"), "plain");
    }

    #[test]
    fn recordings_fit_the_window() {
        assert_eq!(fit_pps(9000.0), 100.0);
        assert_eq!(fit_pps(1000.0), MAX_PPS);
        assert_eq!(fit_pps(600_000.0), MIN_PPS);
        assert_eq!(fit_pps(0.0), 100.0);
    }
}
