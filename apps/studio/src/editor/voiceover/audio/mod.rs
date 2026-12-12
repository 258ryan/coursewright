//! The voiceover's audio: decoding a recording into [`Peaks`](super::peaks::Peaks)
//! and playing it. With Web Audio in the browser (`browser`); in the Mac app
//! decoded in Rust and played by its window (`native`).

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
pub use browser::*;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

/// Samples a second in a recorded take: plenty for speech, and a minute of it
/// stays under 3 MB.
pub const TAKE_RATE: u32 = 22_050;

/// Whether this build can record from a microphone.
pub const CAN_RECORD: bool = cfg!(not(target_arch = "wasm32"));

/// 16-bit mono samples (little-endian) as a WAV file, which every browser,
/// LMS and this app can play.
pub fn wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let len = pcm.len() as u32;
    let mut out = Vec::with_capacity(pcm.len() + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    out.extend_from_slice(&[1, 0, 1, 0]);
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&[2, 0, 16, 0]);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Offer `text` to the user as a file called `name`.
pub fn save_text(name: &str, mime: &str, text: &str) {
    let (name, mime, bytes) = (name.to_owned(), mime.to_owned(), text.as_bytes().to_vec());
    dioxus::prelude::spawn(async move {
        crate::page::save_file(&name, &mime, bytes).await;
    });
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_take_is_a_wav_the_app_can_read() {
        let pcm: Vec<u8> = (0..22_050i32).flat_map(|i| ((i % 100 * 300) as i16).to_le_bytes()).collect();
        let (samples, rate) = super::native::samples(super::wav(&pcm, super::TAKE_RATE)).expect("readable");
        assert_eq!((samples.len(), rate), (22_050, super::TAKE_RATE), "one second");
    }
}
