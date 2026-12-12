//! The learner-facing player UI: the chrome a course's layout asks for,
//! panels, quiz panel, results, and the engine wiring. Shared by `player-web` and the studio's preview.

#[macro_use]
mod i18n;
mod app;
mod chrome;
mod dialog;
mod focus;
mod icons;
mod lms;
mod look;
mod narration;
mod voices;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod panels;
mod quiz;
mod shell;
mod transition;
mod xapi;

pub use app::{Player, STYLES};
pub use i18n::lang_for;
/// An audio element in the Mac app's window, driven from Rust.
#[cfg(not(target_arch = "wasm32"))]
pub use native::Audio as NativeAudio;
pub use xapi::{xapi_start, XapiStart};
