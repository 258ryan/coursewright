//! A self-hosted video with a chapter list and a transcript beside it.
//!
//! The video keeps its native controls (they are keyboard and screen reader
//! accessible, with fullscreen and captions). Chapters and the transcript
//! are the player's own: a chapter button seeks, the current chapter and
//! line follow the video, and the transcript is read from the video's caption
//! tracks, so it needs no extra file.

use dioxus::prelude::*;
use scormcraft_core::schema::VideoChapter;

use super::{BlockEvent, Env};
use scormcraft_core::Id;

/// The chapter showing at `time`: the last one that has started. Chapters
/// are in the order authored, which need not be time order.
pub fn current_chapter(chapters: &[VideoChapter], time: f64) -> Option<usize> {
    chapters.iter().enumerate().filter(|(_, c)| c.at_sec <= time).max_by(|a, b| a.1.at_sec.total_cmp(&b.1.at_sec)).map(|(i, _)| i)
}

/// `m:ss`.
pub fn clock(sec: f64) -> String {
    let s = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// One line of the transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub at: f64,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Chapters,
    Transcript,
}

#[component]
pub fn VideoPlayer(
    block: Id,
    src: String,
    autoplay: bool,
    tracks: Vec<(String, String)>,
    chapters: Vec<VideoChapter>,
    /// The block is wide enough for the panel beside the video.
    wide: bool,
    /// Where the trimmed video starts and stops, in seconds.
    start: f64,
    end: Option<f64>,
) -> Element {
    let env = use_context::<Env>();
    let dom = format!("scormcraft-video-{block}");
    // Set once the trimmed end has counted as the video finishing.
    let mut done = use_signal(|| false);
    let mut time = use_signal(|| 0.0f64);
    let mut lines = use_signal(Vec::<Line>::new);
    let mut tab = use_signal(|| if chapters.is_empty() { Tab::Transcript } else { Tab::Chapters });
    let has_tracks = !tracks.is_empty();
    let has_lines = !lines.read().is_empty();
    let show_panel = !chapters.is_empty() || has_tracks;
    let at = *time.read();
    let cur_chapter = current_chapter(&chapters, at);
    let cur_line = lines.read().iter().rposition(|l| l.at <= at);
    let direction = if wide { "row" } else { "column" };

    rsx! {
        div { style: "display:flex;flex-direction:{direction};gap:12px;width:100%;height:100%;font:16px system-ui,sans-serif;color:#152033;",
            video {
                id: "{dom}",
                src: "{src}",
                controls: true,
                autoplay: autoplay && !env.editing,
                playsinline: true,
                onkeydown: move |e| e.stop_propagation(),
                style: "flex:1 1 0;min-width:0;min-height:0;width:100%;background:#000;border-radius:8px;",
                ontimeupdate: {
                    let dom = dom.clone();
                    let id = block.clone();
                    move |_| {
                        let dom = dom.clone();
                        let id = id.clone();
                        spawn(async move {
                            let now = dom::current_time(&dom).await;
                            time.set(now);
                            if end.is_some_and(|e| now >= e) && !*done.peek() {
                                done.set(true);
                                dom::pause(&dom);
                                env.emit.call(BlockEvent::MediaEnded(id));
                            } else if now + 0.25 < start {
                                dom::seek(&dom, start);
                            }
                        });
                    }
                },
                onplay: {
                    let dom = dom.clone();
                    move |_| {
                        let dom = dom.clone();
                        spawn(async move {
                            // Playing again from the trimmed end starts over.
                            let now = dom::current_time(&dom).await;
                            if now < start || end.is_some_and(|e| now >= e) {
                                dom::seek(&dom, start);
                            }
                            done.set(false);
                        });
                    }
                },
                onloadedmetadata: {
                    let dom = dom.clone();
                    move |_| {
                        let dom = dom.clone();
                        spawn(async move {
                            if start > 0.0 {
                                dom::seek(&dom, start);
                            }
                            // Cues arrive a moment after the tracks are switched on.
                            dom::load_cues(&dom);
                            wait(400).await;
                            lines.set(dom::read_cues(&dom).await);
                        });
                    }
                },
                onended: {
                    let id = block.clone();
                    move |_| {
                        if !*done.peek() {
                            env.emit.call(BlockEvent::MediaEnded(id.clone()))
                        }
                    }
                },
                for (lang, url) in tracks.iter() {
                    track { key: "{lang}", kind: "captions", srclang: "{lang}", src: "{url}" }
                }
            }
            if show_panel {
                aside { "aria-label": "Chapters and transcript", style: "flex:0 0 {panel_basis(wide)};min-width:0;min-height:0;display:flex;flex-direction:column;border:1px solid #D5DBE4;border-radius:8px;overflow:hidden;background:#fff;",
                    if !chapters.is_empty() && (has_tracks || has_lines) {
                        div { style: "display:grid;grid-template-columns:repeat(2,minmax(0,1fr));border-bottom:1px solid #D5DBE4;",
                            for (t , label) in [(Tab::Chapters, "Chapters"), (Tab::Transcript, "Transcript")] {
                                button {
                                    key: "{label}",
                                    r#type: "button",
                                    "aria-pressed": "{tab() == t}",
                                    style: "height:48px;border:0;border-bottom:3px solid {tab_bar(tab() == t)};background:#fff;color:{tab_ink(tab() == t)};font:700 15px system-ui,sans-serif;cursor:pointer;",
                                    onclick: move |_| tab.set(t),
                                    "{label}"
                                }
                            }
                        }
                    }
                    div { style: "padding:8px;display:flex;flex-direction:column;gap:4px;overflow:auto;min-height:0;",
                        if tab() == Tab::Chapters && !chapters.is_empty() {
                            for (i , c) in chapters.iter().cloned().enumerate() {
                                button {
                                    key: "{i}",
                                    r#type: "button",
                                    "aria-current": if cur_chapter == Some(i) { "true" } else { "false" },
                                    style: "display:flex;align-items:center;gap:12px;min-height:52px;padding:6px 10px;border:0;border-radius:6px;background:{row_bg(cur_chapter == Some(i))};color:#152033;text-align:left;font:inherit;cursor:pointer;",
                                    onclick: {
                                        let dom = dom.clone();
                                        move |_| {
                                            dom::seek(&dom, c.at_sec);
                                            time.set(c.at_sec);
                                        }
                                    },
                                    span { style: "flex:none;width:46px;font-size:14px;font-weight:700;font-variant-numeric:tabular-nums;color:#45526A;", "{clock(c.at_sec)}" }
                                    span { style: "flex:1;font-size:16px;font-weight:{weight(cur_chapter == Some(i))};", "{c.title}" }
                                }
                            }
                        } else {
                            for (i , l) in lines.read().iter().cloned().enumerate() {
                                button {
                                    key: "{i}",
                                    r#type: "button",
                                    "aria-current": if cur_line == Some(i) { "true" } else { "false" },
                                    style: "display:flex;gap:10px;padding:8px 10px;border:0;border-radius:6px;background:{row_bg(cur_line == Some(i))};color:#152033;text-align:left;font:inherit;cursor:pointer;",
                                    onclick: {
                                        let dom = dom.clone();
                                        move |_| {
                                            dom::seek(&dom, l.at);
                                            time.set(l.at);
                                        }
                                    },
                                    span { style: "flex:none;width:38px;padding-top:2px;font-size:13px;font-weight:700;color:#45526A;font-variant-numeric:tabular-nums;", "{clock(l.at)}" }
                                    span { style: "font-size:16px;line-height:1.5;font-weight:{weight(cur_line == Some(i))};", "{l.text}" }
                                }
                            }
                            if lines.read().is_empty() {
                                p { style: "margin:8px;color:#45526A;", "No transcript for this video." }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Speeds the audio's speed button steps through.
const SPEEDS: [f64; 5] = [1.0, 1.25, 1.5, 2.0, 0.75];

/// The speed after `current`.
pub fn next_speed(current: f64) -> f64 {
    let at = SPEEDS.iter().position(|s| (s - current).abs() < 1e-6).unwrap_or(SPEEDS.len() - 1);
    SPEEDS[(at + 1) % SPEEDS.len()]
}

/// How many bars the waveform has.
const BARS: usize = 48;

/// Heights of the waveform's bars, 28 to 100 percent. It is a picture of
/// progress, not of the sound: the same shape for every recording.
pub fn bar_heights() -> Vec<u32> {
    (0..BARS).map(|i| {
        let i = i as f64;
        (100.0 * (0.28 + 0.72 * ((i * 1.7).sin() * (i * 0.43).cos()).abs())).round() as u32
    }).collect()
}

/// Audio with its own controls and the transcript beside them: play, back
/// ten seconds, speed, a waveform that is also the position slider, and the
/// transcript from the audio's caption tracks.
#[component]
pub fn AudioPlayer(block: Id, src: String, autoplay: bool, tracks: Vec<(String, String)>, wide: bool) -> Element {
    let env = use_context::<Env>();
    let dom = format!("scormcraft-audio-{block}");
    let mut time = use_signal(|| 0.0f64);
    let mut length = use_signal(|| 0.0f64);
    let mut playing = use_signal(|| false);
    let mut speed = use_signal(|| 1.0f64);
    let mut lines = use_signal(Vec::<Line>::new);
    let (at, total) = (*time.read(), *length.read());
    let cur_line = lines.read().iter().rposition(|l| l.at <= at).filter(|_| at > 0.0);
    let played = if total > 0.0 { (at / total * BARS as f64).floor() as usize } else { 0 };
    let direction = if wide { "row" } else { "column" };
    let label = if playing() { "Pause" } else { "Play" };

    rsx! {
        div { style: "display:flex;flex-direction:{direction};gap:16px;width:100%;height:100%;font:16px system-ui,sans-serif;color:#152033;",
            audio {
                id: "{dom}",
                src: "{src}",
                autoplay: autoplay && !env.editing,
                preload: "metadata",
                onkeydown: move |e| e.stop_propagation(),
                ontimeupdate: {
                    let dom = dom.clone();
                    move |_| {
                        let dom = dom.clone();
                        spawn(async move { time.set(dom::current_time(&dom).await) });
                    }
                },
                ondurationchange: {
                    let dom = dom.clone();
                    move |_| {
                        let dom = dom.clone();
                        spawn(async move { length.set(dom::duration(&dom).await) });
                    }
                },
                onloadedmetadata: {
                    let dom = dom.clone();
                    move |_| {
                        let dom = dom.clone();
                        spawn(async move {
                            length.set(dom::duration(&dom).await);
                            dom::load_cues(&dom);
                            wait(400).await;
                            lines.set(dom::read_cues(&dom).await);
                        });
                    }
                },
                onplay: move |_| playing.set(true),
                onpause: move |_| playing.set(false),
                onended: {
                    let id = block.clone();
                    move |_| {
                        playing.set(false);
                        env.emit.call(BlockEvent::MediaEnded(id.clone()));
                    }
                },
                for (lang, url) in tracks.iter() {
                    track { key: "{lang}", kind: "captions", srclang: "{lang}", src: "{url}" }
                }
            }
            section { "aria-label": "Audio player", style: "flex:1 1 0;min-width:0;background:#F3F5F9;border-radius:10px;padding:20px;display:flex;flex-direction:column;justify-content:center;gap:18px;",
                div { style: "height:72px;display:flex;align-items:center;gap:3px;", "aria-hidden": "true",
                    for (i , h) in bar_heights().into_iter().enumerate() {
                        div { key: "{i}", style: "flex:1;min-width:2px;height:{h}%;border-radius:999px;background:{bar_color(i < played)};" }
                    }
                }
                input {
                    r#type: "range",
                    min: "0",
                    max: "{total.round()}",
                    step: "1",
                    value: "{at.round()}",
                    disabled: total <= 0.0,
                    "aria-label": "Audio position",
                    "aria-valuetext": "{clock(at)} of {clock(total)}",
                    style: "width:100%;accent-color:#1B3A6B;",
                    onkeydown: move |e| e.stop_propagation(),
                    oninput: {
                        let dom = dom.clone();
                        move |e| if let Ok(v) = e.value().parse::<f64>() {
                            dom::seek(&dom, v);
                            time.set(v);
                        }
                    },
                }
                div { style: "display:flex;flex-wrap:wrap;align-items:center;gap:10px;",
                    button {
                        r#type: "button",
                        "aria-label": "{label}",
                        style: "width:60px;height:60px;flex:none;border:0;border-radius:50%;background:#1B3A6B;color:#fff;display:flex;align-items:center;justify-content:center;cursor:pointer;box-shadow:0 6px 16px rgba(27,58,107,0.3);",
                        onclick: {
                            let dom = dom.clone();
                            move |_| dom::toggle_play(&dom)
                        },
                        svg { width: "24", height: "24", view_box: "0 0 24 24", fill: "currentColor", "aria-hidden": "true",
                            if playing() {
                                rect { x: "6", y: "5", width: "4", height: "14", rx: "1" }
                                rect { x: "14", y: "5", width: "4", height: "14", rx: "1" }
                            } else {
                                path { d: "M7 4.5v15l12-7.5z" }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        "aria-label": "Back 10 seconds",
                        style: "width:44px;height:44px;border:1px solid #D5DBE4;border-radius:50%;background:#fff;color:#152033;font:700 13px system-ui,sans-serif;cursor:pointer;",
                        onclick: {
                            let dom = dom.clone();
                            move |_| {
                                let dom = dom.clone();
                                spawn(async move {
                                    let to = (dom::current_time(&dom).await - 10.0).max(0.0);
                                    dom::seek(&dom, to);
                                    time.set(to);
                                });
                            }
                        },
                        "-10"
                    }
                    span { style: "font-size:15px;font-weight:600;font-variant-numeric:tabular-nums;padding:0 4px;", "{clock(at)} / {clock(total)}" }
                    div { style: "flex:1;" }
                    button {
                        r#type: "button",
                        "aria-label": "Playback speed {speed}×",
                        style: "height:44px;min-width:56px;padding:0 12px;border:1px solid #D5DBE4;border-radius:999px;background:#fff;color:#152033;font:700 14px system-ui,sans-serif;cursor:pointer;",
                        onclick: {
                            let dom = dom.clone();
                            move |_| {
                                let next = next_speed(speed());
                                speed.set(next);
                                dom::set_rate(&dom, next);
                            }
                        },
                        "{speed}×"
                    }
                }
            }
            if !tracks.is_empty() {
                section { "aria-label": "Transcript", style: "flex:1.2 1 0;min-width:0;min-height:0;display:flex;flex-direction:column;gap:6px;overflow:auto;",
                    span { style: "font-size:13px;font-weight:700;letter-spacing:0.06em;text-transform:uppercase;color:#45526A;padding:0 10px 4px;", "Transcript" }
                    for (i , l) in lines.read().iter().cloned().enumerate() {
                        button {
                            key: "{i}",
                            r#type: "button",
                            "aria-current": if cur_line == Some(i) { "true" } else { "false" },
                            style: "display:flex;gap:12px;padding:10px;border:0;border-radius:6px;background:{row_bg(cur_line == Some(i))};color:#152033;text-align:left;font:inherit;cursor:pointer;",
                            onclick: {
                                let dom = dom.clone();
                                move |_| {
                                    dom::seek(&dom, l.at);
                                    time.set(l.at);
                                    if !playing() {
                                        dom::toggle_play(&dom);
                                    }
                                }
                            },
                            span { style: "flex:none;width:36px;font-size:13px;font-weight:700;color:#45526A;font-variant-numeric:tabular-nums;padding-top:3px;", "{clock(l.at)}" }
                            span { style: "font-size:17px;line-height:1.55;font-weight:{weight(cur_line == Some(i))};", "{l.text}" }
                        }
                    }
                }
            }
        }
    }
}

fn bar_color(played: bool) -> &'static str {
    if played { "#1B3A6B" } else { "#C3CCD9" }
}

fn panel_basis(wide: bool) -> &'static str {
    if wide { "32%" } else { "40%" }
}

fn tab_bar(on: bool) -> &'static str {
    if on { "#1B3A6B" } else { "transparent" }
}

fn tab_ink(on: bool) -> &'static str {
    if on { "#1B3A6B" } else { "#45526A" }
}

fn row_bg(on: bool) -> &'static str {
    if on { "#E3EBF7" } else { "transparent" }
}

fn weight(on: bool) -> &'static str {
    if on { "700" } else { "500" }
}

/// Wait `ms`.
async fn wait(ms: u32) {
    scormcraft_platform::sleep(ms).await;
}

/// Reading and moving the video element: through web-sys in the browser,
/// through the window in the Mac app (`crate::native::media`). Reads are
/// async for the app's sake.
#[cfg(target_arch = "wasm32")]
mod dom {
    pub use super::dom_web::*;
}
#[cfg(not(target_arch = "wasm32"))]
mod dom {
    pub use crate::native::media::*;
}

#[cfg(target_arch = "wasm32")]
mod dom_web {
    use web_sys::wasm_bindgen::JsCast;

    use super::Line;

    fn media(id: &str) -> Option<web_sys::HtmlMediaElement> {
        web_sys::window()?.document()?.get_element_by_id(id)?.dyn_into().ok()
    }

    pub async fn current_time(id: &str) -> f64 {
        media(id).map(|m| m.current_time()).unwrap_or(0.0)
    }

    pub async fn duration(id: &str) -> f64 {
        media(id).map(|m| m.duration()).filter(|d| d.is_finite()).unwrap_or(0.0)
    }

    pub fn toggle_play(id: &str) {
        if let Some(m) = media(id) {
            if m.paused() {
                // A refusal rejects the promise; the controls follow the element's events.
                let _ = m.play();
            } else {
                let _ = m.pause();
            }
        }
    }

    pub fn pause(id: &str) {
        if let Some(m) = media(id) {
            let _ = m.pause();
        }
    }

    pub fn set_rate(id: &str, rate: f64) {
        if let Some(m) = media(id) {
            m.set_playback_rate(rate);
        }
    }

    pub fn seek(id: &str, sec: f64) {
        if let Some(m) = media(id) {
            m.set_current_time(sec);
        }
    }

    /// Switch every caption track to hidden, which loads its cues without
    /// showing them over the video (the native controls still offer them).
    pub fn load_cues(id: &str) {
        let Some(m) = media(id) else { return };
        let tracks = m.text_tracks();
        if let Some(tracks) = tracks {
            for i in 0..tracks.length() {
                if let Some(t) = tracks.get(i) {
                    if t.mode() == web_sys::TextTrackMode::Disabled {
                        t.set_mode(web_sys::TextTrackMode::Hidden);
                    }
                }
            }
        }
    }

    /// The cues of the first track that has any.
    pub async fn read_cues(id: &str) -> Vec<Line> {
        let Some(tracks) = media(id).and_then(|m| m.text_tracks()) else { return Vec::new() };
        for i in 0..tracks.length() {
            let Some(cues) = tracks.get(i).and_then(|t| t.cues()) else { continue };
            let mut out = Vec::new();
            for j in 0..cues.length() {
                // The cue list is indexed, and a WebVTT cue carries its text;
                // neither has a typed accessor, so they are read by name.
                let Ok(cue) = js_sys::Reflect::get_u32(cues.as_ref(), j) else { continue };
                let field = |name: &str| js_sys::Reflect::get(&cue, &name.into()).ok();
                let text = field("text").and_then(|v| v.as_string()).unwrap_or_default();
                let start = field("startTime").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let text = text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
                if !text.is_empty() {
                    out.push(Line { at: start, text });
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(at: f64) -> VideoChapter {
        VideoChapter { at_sec: at, title: format!("at {at}") }
    }

    #[test]
    fn the_current_chapter_is_the_last_one_started() {
        let chapters = [ch(0.0), ch(45.0), ch(90.0)];
        assert_eq!(current_chapter(&chapters, 0.0), Some(0));
        assert_eq!(current_chapter(&chapters, 44.9), Some(0));
        assert_eq!(current_chapter(&chapters, 45.0), Some(1));
        assert_eq!(current_chapter(&chapters, 500.0), Some(2));
        assert_eq!(current_chapter(&[ch(10.0)], 5.0), None);
        // Authored out of order: still by time.
        assert_eq!(current_chapter(&[ch(90.0), ch(0.0), ch(45.0)], 50.0), Some(2));
    }

    #[test]
    fn the_waveform_has_a_fixed_shape_in_range() {
        let bars = bar_heights();
        assert_eq!(bars.len(), BARS);
        assert!(bars.iter().all(|h| (28..=100).contains(h)));
        assert_eq!(bars, bar_heights());
    }

    #[test]
    fn the_speed_button_cycles_and_comes_back() {
        assert_eq!(next_speed(1.0), 1.25);
        assert_eq!(next_speed(0.75), 1.0);
        assert_eq!(next_speed(9.0), 1.0);
    }

    #[test]
    fn clocks_read_minutes_and_seconds() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(125.7), "2:05");
        assert_eq!(clock(-3.0), "0:00");
    }
}
