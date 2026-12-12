//! Where the slide's recording comes from: an uploaded file, or Kokoro
//! reading a script on the server. A generated recording brings its
//! subtitles with it, timed sentence by sentence.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use scormcraft_core::schema::{GeneratedVoice, SlideAudio};
use scormcraft_api::GenerateVoiceoverRequest;
use scormcraft_core::MediaSrc;

use super::model::{self, clock};
use super::{audio, edit_audio, fit_pps, media_url, Vo};
use crate::api;
use crate::editor::icons::Icon;
use crate::editor::Doc;
use crate::i18n::{mark, tr};
use crate::trf;

/// Kokoro's default voice.
const DEFAULT_VOICE: &str = "af_heart";

/// The engine name stored with a generated recording.
const ENGINE: &str = "kokoro";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Record,
    Generate,
}

#[component]
pub fn Source(audio: Option<SlideAudio>) -> Element {
    let vo = use_context::<Vo>();
    let locale = vo.locale.peek().clone();
    let generated = audio.as_ref().and_then(|a| a.generated.get(&locale).cloned());
    let mut tab = use_signal(|| // Recording is what every version can do; speech generation needs a
        // model the app doesn't ship, so it isn't where an empty slide opens.
        if generated.is_some() { Tab::Generate } else { Tab::Record });
    let has_audio = audio.is_some();
    let made_by = match (&generated, audio.as_ref().and_then(|a| a.duration_ms)) {
        (Some(g), Some(d)) => trf!("Generated with Kokoro · {voice} · {time}", voice = voice_label(&g.voice), time = clock(d)),
        (Some(g), None) => trf!("Generated with Kokoro · {voice}", voice = voice_label(&g.voice)),
        (None, Some(d)) => trf!("Recording · {time}", time = clock(d)),
        (None, None) => tr("Recording").to_owned(),
    };

    rsx! {
        div { class: "vo-source",
            div { class: "vo-tabs", role: "tablist",
                button { r#type: "button", role: "tab", class: if tab() == Tab::Generate { "vo-tab on" } else { "vo-tab" },
                    "aria-selected": if tab() == Tab::Generate { "true" } else { "false" }, onclick: move |_| tab.set(Tab::Generate),
                    Icon { name: "sparkle", size: 15 } {tr("Generate with Kokoro")} }
                button { r#type: "button", role: "tab", class: if tab() == Tab::Record { "vo-tab on" } else { "vo-tab" },
                    "aria-selected": if tab() == Tab::Record { "true" } else { "false" }, onclick: move |_| tab.set(Tab::Record),
                    Icon { name: "mic", size: 15 } if audio::CAN_RECORD { {tr("Record or upload")} } else { {tr("Upload a recording")} } }
                span { class: "studio-spacer" }
                if has_audio {
                    span { class: "vo-made-by", "{made_by}" }
                    RemoveButton {}
                }
            }
            match tab() {
                Tab::Generate => rsx! { Generate { generated } },
                Tab::Record => rsx! { Upload { has_audio } },
            }
        }
    }
}

/// `af_heart` as `Heart`.
fn voice_label(id: &str) -> String {
    let name = id.split_once('_').map_or(id, |(_, n)| n);
    let mut c = name.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[component]
fn RemoveButton() -> Element {
    let doc = use_context::<Doc>();
    let vo = use_context::<Vo>();
    rsx! {
        button { r#type: "button", class: "studio-button ghost small", title: tr("Take the voiceover and its subtitles off this slide (Undo brings them back)"),
            onclick: move |_| {
                vo.pause();
                edit_audio(doc, "remove", |a| *a = None);
                doc.seal();
            },
            Icon { name: "delete", size: 14 } {tr("Remove")}
        }
    }
}

/// Upload `bytes` and make them the slide's recording.
async fn use_recording(doc: Doc, mut vo: Vo, name: &str, mime: &str, bytes: Vec<u8>) {
    vo.busy.set(Some(mark("Reading the recording…")));
    let peaks = match audio::decode(&bytes).await {
            Ok(p) => p,
            Err(e) => {
                vo.busy.set(None);
                return vo.fail(e);
            }
        };
        vo.busy.set(Some(mark("Uploading…")));
        let tenant = doc.tenant.peek().clone();
        let uploaded = api::upload_asset(&tenant, name, mime, bytes).await;
        vo.busy.set(None);
        let src = match uploaded.map(|a| MediaSrc::try_from(a.path.to_string())) {
            Ok(Ok(src)) => src,
            Ok(Err(_)) => return vo.fail(tr("The server gave the recording a path SCORMCraft can't use.")),
            Err(e) => return vo.fail(trf!("Upload failed: {error}", error = e.describe())),
        };
        let duration = peaks.duration_ms();
        vo.decoded.set(Some(media_url(doc, &src)));
        vo.pps.set(fit_pps(duration));
        vo.peaks.set(Some(Ok(peaks)));
        let locale = vo.locale.peek().clone();
        // A new take keeps the subtitles; they can be refitted from the script.
        edit_audio(doc, "upload", |a| {
            let audio = a.get_or_insert_with(|| SlideAudio::new(BTreeMap::new()));
            audio.src.insert(locale.clone(), src);
            audio.duration_ms = Some(duration);
            audio.generated.remove(&locale);
        });
        doc.seal();
}

/// Record a take from the microphone.
#[component]
fn Recorder(has_audio: bool) -> Element {
    let doc = use_context::<Doc>();
    let mut vo = use_context::<Vo>();
    // Seconds recorded so far; `None` when not recording.
    let mut seconds = use_signal(|| None::<u32>);
    use_drop(audio::cancel_recording);
    let start = move |_| async move {
        vo.pause();
        vo.error.set(None);
        if let Err(e) = audio::start_recording().await {
            return vo.fail(e);
        }
        seconds.set(Some(0));
        spawn(async move {
            loop {
                scormcraft_platform::sleep(1000).await;
                let Some(n) = *seconds.peek() else { break };
                seconds.set(Some(n + 1));
            }
        });
    };
    let stop = move |_| async move {
        seconds.set(None);
        match audio::stop_recording().await {
            Ok(wav) => use_recording(doc, vo, "narration.wav", "audio/wav", wav).await,
            Err(e) => vo.fail(e),
        }
    };
    let busy = (vo.busy)().is_some();
    rsx! {
        div { class: "vo-record",
            if let Some(n) = seconds() {
                button { r#type: "button", class: "studio-button", onclick: stop, {tr("Stop recording")} }
                span { class: "vo-recording", role: "status", {trf!("Recording {time}", time = clock(f64::from(n) * 1000.0))} }
            } else {
                button { r#type: "button", class: "studio-button", disabled: busy, onclick: start,
                    Icon { name: "mic", size: 15 }
                    if has_audio { {tr("Record a new take")} } else { {tr("Record with microphone")} }
                }
            }
        }
    }
}

#[component]
fn Upload(has_audio: bool) -> Element {
    let doc = use_context::<Doc>();
    let mut vo = use_context::<Vo>();
    let busy = (vo.busy)();
    let pick = move |e: FormEvent| async move {
        let Some(file) = e.files().into_iter().next() else { return };
        let mime = file.content_type().unwrap_or_else(|| "audio/mpeg".into());
        if !mime.starts_with("audio/") {
            return vo.fail(tr("That isn't an audio file. SCORMCraft takes MP3, WAV, M4A and other recordings."));
        }
        vo.busy.set(Some(mark("Reading the recording…")));
        vo.error.set(None);
        let Ok(bytes) = file.read_bytes().await else {
            vo.busy.set(None);
            return vo.fail(tr("That file couldn't be read."));
        };
        use_recording(doc, vo, &file.name(), &mime, bytes.to_vec()).await;
    };
    rsx! {
        div { class: "vo-panel vo-upload",
            if audio::CAN_RECORD { Recorder { has_audio } }
            label { class: if busy.is_some() { "vo-drop busy" } else { "vo-drop" },
                Icon { name: "upload", size: 22 }
                strong { if has_audio { {tr("Replace the recording")} } else { {tr("Choose a recording")} } }
                small { {tr("MP3, WAV, M4A or OGG. The subtitles stay; use From script to refit them to a new take.")} }
                input { r#type: "file", accept: "audio/*", "aria-label": tr("Choose a recording"), disabled: busy.is_some(), onchange: pick }
            }
            if let Some(b) = busy { span { class: "vo-busy", {tr(b)} } }
        }
    }
}

#[component]
fn Generate(generated: Option<GeneratedVoice>) -> Element {
    let doc = use_context::<Doc>();
    let mut vo = use_context::<Vo>();
    let tenant = doc.tenant.peek().clone();
    let voices = use_resource(move || {
        let tenant = tenant.clone();
        async move { api::voices(&tenant).await }
    });
    let mut voice = use_signal(|| generated.as_ref().map_or(DEFAULT_VOICE.to_owned(), |g| g.voice.clone()));
    let mut speed = use_signal(|| generated.as_ref().map_or(1.0, |g| g.speed));
    let busy = (vo.busy)();
    let script = vo.script.read().clone();
    let words = script.split_whitespace().count();
    let sentences = model::sentences(&script).len();
    let notes = doc.current_slide().and_then(|s| s.base.notes).map(|n| super::strip_tags(&n)).filter(|n| !n.trim().is_empty());

    let run = move |_| async move {
        let text = vo.script.peek().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let (v, sp) = (voice.peek().clone(), *speed.peek());
        vo.busy.set(Some(mark("Kokoro is reading the script…")));
        vo.error.set(None);
        vo.pause();
        let tenant = doc.tenant.peek().clone();
        let made = api::generate_voiceover(&tenant, &GenerateVoiceoverRequest { text: text.clone(), voice: v.clone(), speed: sp }).await;
        vo.busy.set(None);
        let made = match made {
            Ok(m) => m,
            Err(e) => return vo.fail(e.describe()),
        };
        let Ok(src) = MediaSrc::try_from(made.src.clone()) else {
            return vo.fail(tr("The server gave the recording a path SCORMCraft can't use."));
        };
        let locale = vo.locale.peek().clone();
        let cues = model::cues_from_timed(made.sentences.iter().map(|s| (s.text.as_str(), s.start_ms as f64, s.end_ms as f64)));
        edit_audio(doc, "generate", |a| {
            let audio = a.get_or_insert_with(|| SlideAudio::new(BTreeMap::new()));
            audio.src.insert(locale.clone(), src);
            audio.duration_ms = Some(made.duration_ms as f64);
            if cues.is_empty() {
                audio.captions.remove(&locale);
            } else {
                audio.captions.insert(locale.clone(), cues);
            }
            audio.generated.insert(locale.clone(), GeneratedVoice { engine: ENGINE.into(), voice: v, speed: sp, text });
        });
        doc.seal();
    };

    let list = voices.read().clone();
    let (available, options) = match &list {
        Some(Ok(v)) => (v.available, v.voices.clone()),
        Some(Err(_)) | None => (true, Vec::new()),
    };
    let mut languages: Vec<String> = options.iter().map(|v| v.language.clone()).collect();
    languages.dedup();
    let unavailable = match &list {
        Some(Ok(v)) if !v.available => Some(unavailable_message().to_owned()),
        Some(Err(e)) => Some(e.describe()),
        _ => None,
    };

    rsx! {
        div { class: "vo-panel vo-generate",
            label { class: "studio-field vo-script",
                span { class: "vo-script-head",
                    {tr("Script")}
                    span { class: "studio-spacer" }
                    if let Some(n) = notes {
                        button { r#type: "button", class: "vo-link", title: tr("Put this slide's notes in the script"),
                            onclick: move |_| vo.script.set(n.clone()), {tr("Use slide notes")} }
                    }
                    small { {trf!("{words} words · {sentences} sentences", words = words, sentences = sentences)} }
                }
                textarea {
                    rows: "4",
                    maxlength: "50000",
                    placeholder: tr("What the narrator says on this slide. Each sentence becomes a subtitle."),
                    value: "{script}",
                    oninput: move |e| vo.script.set(e.value()),
                    onkeydown: move |e| e.stop_propagation(),
                }
            }
            div { class: "vo-gen-row",
                label { class: "studio-field",
                    span { {tr("Voice")} }
                    select { disabled: !available || options.is_empty(), onchange: move |e| voice.set(e.value()),
                        if options.is_empty() { option { "{voice_label(&voice())}" } }
                        for lang in languages {
                            optgroup { key: "{lang}", label: "{lang}",
                                for v in options.iter().filter(|v| v.language == lang) {
                                    option { key: "{v.id}", value: "{v.id}", selected: v.id == voice(), "{v.name} · {v.gender}" }
                                }
                            }
                        }
                    }
                }
                label { class: "studio-field vo-speed",
                    span { {tr("Speed")} " " em { "{speed():.2}×" } }
                    input { r#type: "range", min: "0.5", max: "2", step: "0.05", value: "{speed()}",
                        oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { speed.set(v) } }
                }
                span { class: "studio-spacer" }
                button { r#type: "button", class: "studio-button", disabled: busy.is_some() || !available || script.trim().is_empty(),
                    title: tr("Replaces this slide's recording and subtitles. Undo brings them back."),
                    onclick: run,
                    Icon { name: "sparkle", size: 15 }
                    if busy.is_some() { {tr("Generating…")} } else { {tr("Generate voiceover")} }
                }
            }
            if let Some(b) = busy { span { class: "vo-busy", {tr(b)} } }
            if let Some(msg) = unavailable { p { class: "vo-note", "{msg}" } }
        }
    }
}

/// Why voiceover can't be generated here, in the words this person needs. The
/// app and the browser version don't include the speech model yet (a download
/// for it is planned); on a self-hosted server it is the admin's to install.
fn unavailable_message() -> &'static str {
    if cfg!(feature = "try") {
        tr("Generating voiceover isn't available in the browser version. You can upload a recording instead, and make subtitles from it.")
    } else if crate::LOCAL {
        tr("Generating voiceover isn't included in this version of SCORMCraft yet: it needs a speech model that a coming update will let you download. You can upload a recording instead, and make subtitles from it.")
    } else {
        tr("Kokoro isn't installed on this server. Set SCORMCRAFT_KOKORO_DIR to the folder with the Kokoro model and restart it.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_ids_read_as_names() {
        assert_eq!(voice_label("af_heart"), "Heart");
        assert_eq!(voice_label("bm_george"), "George");
        assert_eq!(voice_label("plain"), "Plain");
    }
}
