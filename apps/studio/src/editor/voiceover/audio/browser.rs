//! The browser's side of the voiceover: decoding a recording into
//! [`Peaks`] with Web Audio, and playing it.

use web_sys::js_sys::{Promise, Uint8Array};
use web_sys::wasm_bindgen::JsCast;
use web_sys::{AudioBuffer, AudioContext, HtmlAudioElement};

use crate::editor::voiceover::peaks::Peaks;
use crate::i18n::tr;
use crate::trf;

/// Decode a recording (any format the browser plays) into its levels.
pub async fn decode(bytes: &[u8]) -> Result<Peaks, String> {
    let ctx = AudioContext::new().map_err(|_| tr("This browser can't decode audio").to_owned())?;
    let buffer = Uint8Array::from(bytes).buffer();
    let decoded = match ctx.decode_audio_data(&buffer) {
        Ok(p) => wait(p).await,
        Err(_) => Err(()),
    };
    let _ = ctx.close();
    let audio: AudioBuffer = decoded.ok().and_then(|v| v.dyn_into().ok()).ok_or_else(|| tr("The recording couldn't be read").to_owned())?;
    // The loudest of the channels at each moment.
    let mut mono = audio.get_channel_data(0).unwrap_or_default();
    for ch in 1..audio.number_of_channels() {
        if let Ok(data) = audio.get_channel_data(ch) {
            for (m, s) in mono.iter_mut().zip(data) {
                if s.abs() > m.abs() {
                    *m = s;
                }
            }
        }
    }
    Ok(Peaks::from_samples(&mono, audio.sample_rate()))
}

async fn wait(p: Promise) -> Result<web_sys::wasm_bindgen::JsValue, ()> {
    wasm_bindgen_futures::JsFuture::from(p).await.map_err(|_| ())
}

/// Fetch a recording the server holds and decode it.
pub async fn fetch_and_decode(url: &str) -> Result<Peaks, String> {
    let res = gloo_net::http::Request::get(url).send().await.map_err(|e| e.to_string())?;
    if !res.ok() {
        return Err(trf!("The recording couldn't be loaded (HTTP {status})", status = res.status()));
    }
    let bytes = res.binary().await.map_err(|e| e.to_string())?;
    decode(&bytes).await
}

/// Plays one recording. Times are in ms.
#[derive(Clone)]
pub struct Narration {
    el: HtmlAudioElement,
    url: String,
}

impl Narration {
    pub fn new(url: &str) -> Option<Self> {
        let el = HtmlAudioElement::new_with_src(url).ok()?;
        el.set_preload("auto");
        Some(Narration { el, url: url.to_owned() })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Play from `ms`. The browser may refuse; the returned promise is
    /// ignored and [`Narration::playing`] tells.
    pub fn play_from(&self, ms: f64) {
        self.el.set_current_time(ms / 1000.0);
        let _ = self.el.play();
    }

    pub fn pause(&self) {
        let _ = self.el.pause();
    }

    pub fn seek(&self, ms: f64) {
        self.el.set_current_time(ms / 1000.0);
    }

    pub fn time(&self) -> f64 {
        self.el.current_time() * 1000.0
    }

    pub fn playing(&self) -> bool {
        !self.el.paused() && !self.el.ended()
    }
}

/// Recording is only built into the app.
pub async fn start_recording() -> Result<(), String> {
    Err(tr("Recording is available in the app.").into())
}

pub async fn stop_recording() -> Result<Vec<u8>, String> {
    Err(tr("Recording is available in the app.").into())
}

pub fn cancel_recording() {}
