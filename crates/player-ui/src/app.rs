//! The running player: owns the engine, drives its clock, routes learner
//! input to it, and carries out its effects.

use crate::i18n::tr;
use std::collections::BTreeMap;
use std::sync::Arc;

use dioxus::prelude::*;
use scormcraft_core::schema::{
    Course, FeedbackStyle, LocalizedString, PhonePanels, RegionName, SlideTransition, StageSize, SwipeDirection, TransitionType,
};
use scormcraft_core::{Id, LocaleKey};
use scormcraft_player::{Answer, Effect, Input, Player as Engine, Refusal};
use scormcraft_render::components::{BlockEvent, Captions, Env, MorphFrom, ReducedMotion, Reflow, Stage, View};
use scormcraft_render::css::{Assets, BaseUrl};

use crate::chrome::{activation_stays_here, Bar};
use crate::dialog::Dialog;
use crate::focus;
use crate::lms::{self, Lms};
use crate::look::look;
use crate::narration::{Narration, Want};
use crate::panels::{available, Popup, SideContent, SidePanel};
use crate::quiz::{unanswered, FeedbackDialog, QuizPanel};
use crate::shell::{use_shell, Exit, Shell};
use crate::transition::{self, moves, Incoming, Leaving, Outgoing};

pub const STYLES: &str = include_str!("player.css");

/// How often the engine's clock advances.
const TICK_MS: u32 = 50;

/// A transient message for the learner.
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub text: String,
    pub style: FeedbackStyle,
}

/// The last answer checked, for the feedback dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Graded {
    pub id: Id,
    pub grade: scormcraft_player::Grade,
    pub attempts: u32,
    /// Tries still allowed, when the question has a limit.
    pub left: Option<u32>,
}

/// Shared, reactive handle the player's child components use.
#[derive(Clone, Copy)]
pub struct Ctl {
    pub engine: Signal<Engine>,
    pub view: Signal<View>,
    pub toast: Signal<Option<Toast>>,
    pub last_grade: Signal<Option<Graded>>,
    /// Whether the feedback dialog for `last_grade` is up.
    pub feedback_open: Signal<bool>,
    /// Counts "Try again", so the answer inputs start over.
    pub retry_epoch: Signal<u32>,
    /// The answers the learner has entered and not yet submitted.
    pub drafts: Signal<BTreeMap<Id, Answer>>,
    /// Playback speed of the slide clock and the media.
    pub speed: Signal<f64>,
    /// Volume, 0 to 1.
    pub volume: Signal<f64>,
    pub muted: Signal<bool>,
    pub locale: Signal<String>,
    /// Base URL that relative media paths resolve against.
    pub base: Signal<String>,
    /// The slide's voiceover audio.
    pub narration: Narration,
    /// Where focus was when each open layer appeared.
    layer_focus: Signal<Vec<Option<crate::focus::Focusable>>>,
    /// The LMS the course runs in, if any.
    lms: Signal<Option<Lms>>,
}

impl Ctl {
    pub fn send(mut self, input: Input) {
        let submitted = match &input {
            Input::Submit { id, answer } => Some((id.clone(), answer.clone())),
            _ => None,
        };
        let effects = self.engine.write().handle(input);
        self.sync();
        // A graded answer goes to the LMS as it is given.
        if let (Some((qid, answer)), Some(lms)) = (submitted, self.lms.peek().clone()) {
            for e in &effects {
                if let Effect::Graded { id, grade, attempts, .. } = e {
                    if *id == qid {
                        let engine = self.engine.peek();
                        if let Some(q) = engine.slide_questions().into_iter().find(|q| &q.base.id == id) {
                            if engine.course().scoring.track_interactions {
                                let lang = engine.course().metadata.language.to_string();
                                let text = |s: &scormcraft_core::schema::LocalizedString| s.resolve(&lang, &lang).unwrap_or_default().to_owned();
                                lms.answered(q, &answer, grade, *attempts, &text);
                            }
                        }
                    }
                }
            }
        }
        let changed = effects.iter().any(|e| matches!(e, Effect::SlideEntered { .. } | Effect::Status { .. } | Effect::Graded { .. }));
        for e in effects {
            self.apply(e);
        }
        self.narrate();
        if changed {
            self.track(false);
        }
    }

    /// Tell the LMS how the learner is doing, and save their place; with
    /// `end`, finish the session too. Does nothing outside an LMS.
    fn track(self, end: bool) {
        let Some(lms) = self.lms.peek().clone() else { return };
        let Ok(engine) = self.engine.try_read() else { return };
        let state = engine.state();
        let suspend = scormcraft_player::lms::encode_state(state, lms.suspend_limit());
        let location = engine.current_slide().id().to_string();
        let progress = scormcraft_player::lms::Progress {
            completed: state.completed,
            passed: state.passed,
            // Before any answer the score would read 0, which an LMS shows as a fail.
            score: engine.score().filter(|_| engine.has_scored_answers()),
            location: &location,
            suspend_data: &suspend,
            session_ms: lms.session_ms(),
        };
        if end {
            lms.finish(&progress);
        } else {
            lms.report(&progress);
        }
    }

    /// The learner's locale, else the course's language.
    pub(crate) fn locale_key(&self) -> LocaleKey {
        let fallback = self.engine.read().course().metadata.language.clone();
        LocaleKey::try_from(self.locale.read().as_str()).unwrap_or(fallback)
    }

    /// Keep the voiceover in step with the engine's clock.
    fn narrate(self) {
        let locale = self.locale_key();
        let e = self.engine.read();
        let want = Want {
            slide: e.current_slide().id().clone(),
            url: e.narration_src(&locale).map(|src| BaseUrl(self.base.read().clone()).url(src)),
            autoplay: e.narration_autoplay(),
            running: e.narration_running(),
            at_ms: e.state().slide_ms,
            rate: *self.speed.peek(),
            volume: if *self.muted.peek() { 0.0 } else { *self.volume.peek() },
        };
        drop(e);
        self.narration.sync(want);
    }

    pub fn set_speed(mut self, speed: f64) {
        self.speed.set(speed);
        self.levels();
    }

    pub fn set_volume(mut self, volume: f64) {
        self.volume.set(volume.clamp(0.0, 1.0));
        self.muted.set(false);
        self.levels();
    }

    pub fn set_muted(mut self, muted: bool) {
        self.muted.set(muted);
        self.levels();
    }

    /// Carry the speed and volume to the narration and to the media on the slide.
    fn levels(self) {
        self.narrate();
        let volume = if *self.muted.peek() { 0.0 } else { *self.volume.peek() };
        media_levels(volume, *self.speed.peek());
    }

    /// Submit the answers entered on this slide, from one button outside the
    /// questions. Questions already answered right are left alone.
    pub fn submit_all(self) {
        let questions: Vec<_> = self.engine.read().slide_questions().into_iter().cloned().collect();
        let mut sent = false;
        for q in questions {
            let id = q.base.id.clone();
            if self.engine.read().state().answers.get(&id).is_some_and(|r| r.grade.correct) {
                continue;
            }
            let answer = self.drafts.peek().get(&id).cloned().or_else(|| unanswered(&q.kind));
            match answer {
                Some(answer) => {
                    sent = true;
                    self.send(Input::Submit { id, answer });
                }
                None => self.info(rejected_text(true)),
            }
        }
        if !sent && self.toast.peek().is_none() {
            self.info(tr("Nothing left to submit."));
        }
    }

    /// Whether the course is running inside an LMS.
    pub fn in_lms(&self) -> bool {
        self.lms.peek().is_some()
    }

    /// The learner chose to leave: end the LMS session, and try to close
    /// the window (a browser only allows it for a window a script opened).
    pub fn leave(self) {
        self.track(true);
        self.narration.stop();
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = web_sys::window() {
            let _ = w.close();
        }
        // Still here: the browser keeps a window it didn't open by script.
        self.info(if self.in_lms() { tr("Your progress is saved. You can close this window now.") } else { tr("You can close this window now.") });
    }

    /// The learner chose to hear the narration.
    pub fn play_narration(self) {
        let at_ms = self.engine.read().state().slide_ms;
        self.narration.play_now(at_ms);
    }

    fn sync(mut self) {
        let e = self.engine.read();
        let s = e.state();
        let next = View {
            slide_ms: s.slide_ms,
            layer_ms: s.layer_ms.clone(),
            states: e.block_states(),
            classes: s.classes.clone(),
            layers: s.layers.clone(),
            values: e.text_values(),
            timed: false,
            path_ms: s.path_ms,
            path_runs: s.path_runs.clone(),
        };
        drop(e);
        if *self.view.peek() != next {
            self.view.set(next);
        }
    }

    pub fn text(&self, s: &LocalizedString) -> String {
        let e = self.engine.read();
        let fallback = e.course().metadata.language.as_str().to_owned();
        s.resolve(&self.locale.read(), &fallback).unwrap_or_default().to_owned()
    }

    fn apply(mut self, effect: Effect) {
        match effect {
            Effect::SlideEntered { .. } => {
                self.last_grade.set(None);
                self.feedback_open.set(false);
                self.drafts.write().clear();
                self.toast.set(None);
                // The new slide's media start at the learner's speed and volume.
                let (volume, speed) = (if *self.muted.peek() { 0.0 } else { *self.volume.peek() }, *self.speed.peek());
                spawn(async move {
                    scormcraft_platform::sleep(100).await;
                    media_levels(volume, speed);
                });
            }
            Effect::LayerShown { layer_id } => {
                // Focus goes into a layer that opens as a dialog, and back
                // to where it was when the layer closes.
                let before = focus::active();
                self.layer_focus.write().push(before);
                let sel = format!("[data-layer=\"{layer_id}\"]");
                spawn(async move {
                    scormcraft_platform::sleep(0).await;
                    focus::focus_selector(&sel);
                });
            }
            Effect::LayerHidden { .. } => {
                let back = self.layer_focus.write().pop().flatten();
                focus::focus_later(back);
            }
            Effect::PlayMedia { block_id } => media(&block_id, true),
            Effect::PauseMedia { block_id } => media(&block_id, false),
            Effect::StopMedia { block_id } => stop_media(&block_id),
            Effect::PlayAudio { src } => play_audio(&self.base.read(), &src),
            Effect::OpenUrl { url, new_tab } => open_url(&url, new_tab),
            Effect::Feedback { message, style } => {
                let text = self.text(&message);
                self.toast.set(Some(Toast { text, style }));
            }
            Effect::Graded { id, grade, attempts, attempts_left } => {
                // A slide that shows its own right and wrong layers needs no
                // second message from the player.
                let own = {
                    let engine = self.engine.peek();
                    let slide = engine.current_slide();
                    slide.base.freeform_interaction.is_some()
                        && slide.base.triggers.iter().any(|t| matches!(t.event, scormcraft_core::schema::TriggerEvent::QuizPass { .. } | scormcraft_core::schema::TriggerEvent::QuizFail { .. }))
                };
                self.last_grade.set(Some(Graded { id, grade, attempts, left: attempts_left }));
                self.feedback_open.set(!own);
            }
            Effect::AnswerRejected { incomplete, .. } => self.info(rejected_text(incomplete)),
            Effect::Refused { reason } => {
                if let Some(text) = refusal_text(reason) {
                    self.info(text);
                }
            }
            Effect::Status { completed, passed, score } => {
                tracing_status(completed, passed, score);
            }
            Effect::SubmitAnswers => self.submit_all(),
            Effect::ExitCourse => self.leave(),
            Effect::TriggerLimit { slide_id } => {
                trigger_limit_log(&slide_id);
                self.info(tr("Something on this slide kept repeating, so it was stopped."));
            }
            _ => {}
        }
    }

    /// Show an informational toast.
    fn info(mut self, text: &str) {
        self.toast.set(Some(Toast { text: text.into(), style: FeedbackStyle::Info }));
    }
}

fn rejected_text(incomplete: bool) -> &'static str {
    if incomplete { tr("Please answer before submitting.") } else { tr("That answer can't be accepted.") }
}

/// What the learner is told when the engine refuses. The rest (at the start
/// or end, back not allowed, an unknown trigger target) pass silently.
fn refusal_text(reason: Refusal) -> Option<&'static str> {
    Some(match reason {
        Refusal::SlideIncomplete => tr("Finish this slide to continue."),
        Refusal::Locked => tr("Navigation is locked for now."),
        Refusal::NotVisited | Refusal::SceneLocked => tr("That part of the course isn't available yet."),
        Refusal::NoAttemptsLeft => tr("No attempts left for this question."),
        _ => return None,
    })
}

// Media is driven through web-sys rather than `document::eval`: eval needs
// `'unsafe-eval'` in a page's Content-Security-Policy, and the studio's
// policy doesn't allow it.

fn play_audio(base: &str, src: &scormcraft_core::MediaSrc) {
    let url = BaseUrl(base.to_owned()).url(src);
    #[cfg(not(target_arch = "wasm32"))]
    crate::native::play_audio(&url);
    #[cfg(target_arch = "wasm32")]
    if let Ok(audio) = web_sys::HtmlAudioElement::new_with_src(&url) {
        // In the page so that it takes its turn with the other sounds.
        crate::narration::in_page(&audio);
        // A refusal (autoplay policy) rejects the promise; nothing to do.
        let _ = audio.play();
    }
}

/// Opened without an opener or referrer, so the page can't reach back into
/// the player.
fn open_url(url: &str, new_tab: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = new_tab;
        crate::native::open_url(url);
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(w) = web_sys::window() {
        let target = if new_tab { "_blank" } else { "_self" };
        let _ = w.open_with_url_and_target_and_features(url, target, "noopener,noreferrer");
    }
}

/// Play or pause the media element inside a block. Ids are validated
/// UUIDs, so they are safe in a selector.
#[cfg(not(target_arch = "wasm32"))]
fn media(block: &Id, play: bool) {
    crate::native::media(block.as_str(), play);
}

/// Play or pause the media element inside a block. Ids are validated
/// UUIDs, so they are safe in a selector.
#[cfg(target_arch = "wasm32")]
fn media(block: &Id, play: bool) {
    use web_sys::wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let selector = format!("[data-id=\"{block}\"] video, [data-id=\"{block}\"] audio");
    let Ok(Some(el)) = doc.query_selector(&selector) else { return };
    let Ok(m) = el.dyn_into::<web_sys::HtmlMediaElement>() else { return };
    if play {
        let _ = m.play();
    } else {
        let _ = m.pause();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn stop_media(block: &Id) {
    crate::native::stop_media(block.as_str());
}

/// Pause the media element inside a block and rewind it.
#[cfg(target_arch = "wasm32")]
fn stop_media(block: &Id) {
    use web_sys::wasm_bindgen::JsCast;
    media(block, false);
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let selector = format!("[data-id=\"{block}\"] video, [data-id=\"{block}\"] audio");
    let Ok(Some(el)) = doc.query_selector(&selector) else { return };
    if let Ok(m) = el.dyn_into::<web_sys::HtmlMediaElement>() {
        m.set_current_time(0.0);
    }
}

/// Set the volume and speed of the video and audio blocks on the slide.
#[cfg(not(target_arch = "wasm32"))]
fn media_levels(volume: f64, speed: f64) {
    crate::native::media_levels(volume, speed);
}

/// Set the volume and speed of the video and audio blocks on the slide.
#[cfg(target_arch = "wasm32")]
fn media_levels(volume: f64, speed: f64) {
    use web_sys::wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let Ok(list) = doc.query_selector_all(".scormcraft-stage video, .scormcraft-stage audio") else { return };
    for i in 0..list.length() {
        if let Some(m) = list.item(i).and_then(|n| n.dyn_into::<web_sys::HtmlMediaElement>().ok()) {
            m.set_volume(volume);
            m.set_playback_rate(speed);
        }
    }
}

fn trigger_limit_log(slide_id: &scormcraft_core::Id) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("scormcraft: trigger chain stopped after {} actions on slide {slide_id}", scormcraft_player::engine::MAX_CHAIN_ACTIONS);
    #[cfg(target_arch = "wasm32")]
    web_sys::console::warn_1(&format!("scormcraft: trigger chain stopped after {} actions on slide {slide_id}", scormcraft_player::engine::MAX_CHAIN_ACTIONS).into());
}

fn tracing_status(completed: bool, passed: Option<bool>, score: Option<f64>) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("scormcraft: completed={completed} passed={passed:?} score={score:?}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&format!("scormcraft: completed={completed} passed={passed:?} score={score:?}").into());
}

fn now_ms() -> f64 {
    scormcraft_platform::now_ms()
}

/// The engine input for something the learner did to a block.
fn block_input(e: BlockEvent) -> Input {
    match e {
        BlockEvent::Click(block_id) => Input::Click { block_id },
        BlockEvent::Hover(block_id) => Input::Hover { block_id },
        BlockEvent::Leave(block_id) => Input::Leave { block_id },
        BlockEvent::Down(block_id) => Input::PointerDown { block_id },
        BlockEvent::Up(block_id) => Input::PointerUp { block_id },
        BlockEvent::MediaEnded(block_id) => Input::MediaEnded { block_id },
        BlockEvent::CloseLayer(layer_id) => Input::CloseLayer { layer_id },
        BlockEvent::Drop { source, target } => Input::DragDrop { source_id: source, target_id: target },
        BlockEvent::Input { variable, value } => Input::SetVariable { variable_id: variable, value },
    }
}

/// Arrow keys navigate; characters and Enter go to keyPress triggers.
fn key_input(key: Key) -> Option<Input> {
    match key {
        Key::ArrowRight => Some(Input::Next),
        Key::ArrowLeft => Some(Input::Prev),
        Key::Character(c) => Some(Input::KeyPress { key: c }),
        Key::Enter => Some(Input::KeyPress { key: "Enter".into() }),
        _ => None,
    }
}

/// Longest tick sent to the engine, so a backgrounded tab doesn't jump the
/// timeline forward when it wakes.
const MAX_TICK_MS: f64 = 1000.0;

/// Start the engine once (jumping to `start_at` if given), then advance its
/// clock every [`TICK_MS`].
fn use_engine_clock(ctl: Ctl, start_at: Option<Id>) {
    use_hook(move || {
        ctl.send(Input::Start);
        if let Some(slide_id) = start_at {
            ctl.send(Input::GoToSlide { slide_id });
        }
        // A resumed engine has already started, so says nothing above.
        ctl.track(false);
    });
    use_future(move || async move {
        let mut last = now_ms();
        loop {
            scormcraft_platform::sleep(TICK_MS).await;
            let t = now_ms();
            ctl.send(Input::Tick { ms: (t - last).min(MAX_TICK_MS) * *ctl.speed.peek() });
            last = t;
        }
    });
}

/// Shortest swipe, in px, and longest, in ms.
const SWIPE_PX: f64 = 60.0;
const SWIPE_MS: f64 = 700.0;

/// The swipe a pointer movement of `dx`, `dy` px over `ms` made, if any: a
/// quick, mostly straight stroke. Vertical ones only when `vertical`.
fn swipe(dx: f64, dy: f64, ms: f64, vertical: bool) -> Option<SwipeDirection> {
    if ms > SWIPE_MS {
        return None;
    }
    if dx.abs() >= SWIPE_PX && dx.abs() > 1.5 * dy.abs() {
        return Some(if dx < 0.0 { SwipeDirection::Left } else { SwipeDirection::Right });
    }
    if vertical && dy.abs() >= SWIPE_PX && dy.abs() > 1.5 * dx.abs() {
        return Some(if dy < 0.0 { SwipeDirection::Up } else { SwipeDirection::Down });
    }
    None
}

#[cfg(test)]
mod swipe_tests {
    use super::*;

    #[test]
    fn a_quick_straight_stroke_is_a_swipe() {
        assert_eq!(swipe(-120.0, 10.0, 200.0, true), Some(SwipeDirection::Left));
        assert_eq!(swipe(0.0, 90.0, 200.0, true), Some(SwipeDirection::Down));
        assert_eq!(swipe(0.0, 90.0, 200.0, false), None, "a page that scrolls keeps vertical strokes");
        assert_eq!(swipe(-120.0, 100.0, 200.0, true), None, "diagonal");
        assert_eq!(swipe(-120.0, 0.0, 900.0, true), None, "slow");
        assert_eq!(swipe(-30.0, 0.0, 100.0, true), None, "short");
    }
}

/// Whether the learner's system asks for reduced motion.
fn prefers_reduced_motion() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return false;
    #[cfg(target_arch = "wasm32")]
    web_sys::window()
        .and_then(|w| w.match_media("(prefers-reduced-motion: reduce)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// Play `course`. `start_at` opens a particular slide first; whether the
/// learner may jump there follows the course's navigation rules.
///
/// With `lms`, the player looks for the LMS it may be running in, reports
/// to it and resumes the learner where it last saw them (see [`lms`]).
///
/// The chrome follows the course's `theme.player` (see `docs/player.md`).
///
/// `showing`, if given, is kept set to the slide on screen, for a page
/// around the player that needs it (the review page attaches comments to it).
#[component]
pub fn Player(
    course: Arc<Course>,
    base: String,
    start_at: Option<Id>,
    #[props(default)] lms: bool,
    /// An xAPI launch, from [`crate::xapi_start`]. Wins over `lms`.
    #[props(default)] xapi: Option<crate::XapiStart>,
    #[props(default)] showing: Option<Signal<Option<Id>>>,
) -> Element {
    // The player's own words follow the course's language.
    crate::i18n::set(crate::i18n::lang_for(course.metadata.language.as_str()));
    // Text under the course's minimum size is shown at it.
    let course = use_hook(move || match course.a11y {
        Some(_) => {
            let mut c = (*course).clone();
            scormcraft_a11y::enforce_minimum_text(&mut c);
            Arc::new(c)
        }
        None => course,
    });
    let contrast = if course.a11y.as_ref().is_some_and(|a| a.high_contrast) { "more" } else { "normal" };
    let seed = (scormcraft_platform::random() * u32::MAX as f64) as u64;
    // An xAPI launch read its saved place before the player started; a
    // SCORM LMS is asked now.
    let (session, resume) = use_hook(|| match xapi {
        Some(start) => {
            let (session, resume) = Lms::from_xapi(start, course.clone());
            (Some(session), resume)
        }
        None => {
            let session = if lms { Lms::connect() } else { None };
            let resume = session.as_ref().map(Lms::resume).unwrap_or_default();
            (session, resume)
        }
    });
    let engine = use_signal(|| match resume.state.clone() {
        Some(saved) => Engine::resume(course.clone(), saved),
        None => Engine::new(course.clone(), seed),
    });
    let view = use_signal(View::default);
    let locale = use_signal(|| course.metadata.language.to_string());
    let base_url = use_signal(|| base.clone());
    let narration = use_hook(Narration::new);
    let ctl = Ctl {
        engine,
        view,
        toast: use_signal(|| None),
        last_grade: use_signal(|| None),
        feedback_open: use_signal(|| false),
        retry_epoch: use_signal(|| 0),
        drafts: use_signal(BTreeMap::new),
        speed: use_signal(|| 1.0),
        volume: use_signal(|| 1.0),
        muted: use_signal(|| false),
        locale,
        base: base_url,
        narration,
        layer_focus: use_signal(Vec::new),
        lms: use_signal(|| session.clone()),
    };
    use_hook(move || {
        if ctl.lms.peek().is_some() {
            lms::on_exit(move || ctl.track(true));
        }
    });
    use_drop(move || narration.stop());
    let layout = course.theme.player.clone().unwrap_or_default().resolve();
    let look = look(&course, &layout);
    let shell = use_shell(layout);

    let emit = Callback::new(move |e: BlockEvent| ctl.send(block_input(e)));
    let course_signal = use_signal(|| course.clone());
    use_context_provider(|| Env {
        course: course_signal,
        assets: BaseUrl(base.clone()),
        locale: locale(),
        view,
        emit,
        editing: false,
    });
    use_context_provider(|| ctl);
    // Reduced motion, from the course or the learner's system setting.
    let reduced = course.a11y.as_ref().is_some_and(|a| a.reduced_motion) || prefers_reduced_motion();
    use_context_provider(|| ReducedMotion(reduced));
    // Back to the slide the LMS has, if the saved position no longer is it.
    let restore = resume.location.and_then(|l| Id::try_from(l).ok()).filter(|l| l != engine.read().current_slide().id());
    use_engine_clock(ctl, start_at.or(restore));
    use_effect(move || {
        let Some(mut showing) = showing else { return };
        let id = engine.read().current_slide().id().clone();
        if showing.peek().as_ref() != Some(&id) {
            showing.set(Some(id));
        }
    });

    let slide_id = engine.read().current_slide().id().clone();
    let transition = slide_transition(&course, &slide_id);
    let has_quiz = !engine.read().slide_questions().is_empty();
    let layout = shell.layout();
    let phone = *shell.phone.read();
    let modal = shell.modal() || *ctl.feedback_open.read();

    // On a phone the controls move to the bottom bar, the title stays on top.
    let (top, bottom) = if phone && layout.phone_bottom_bar {
        let (moved, kept): (Vec<_>, Vec<_>) = layout.top.widgets.iter().cloned().partition(|w| w.is_control());
        (kept, moved.into_iter().chain(layout.bottom.widgets.iter().cloned()).collect())
    } else {
        (layout.top.widgets.clone(), layout.bottom.widgets.clone())
    };
    let breakpoint = layout.breakpoint;
    let drawer = *shell.drawer.read();
    let sheet = layout.phone_panels == PhonePanels::Sheet;
    let popup = *shell.popup.read();
    let exit = *shell.exit.read();
    let mut shell_phone = shell.phone;

    if exit == Exit::Left {
        return rsx! {
            div { class: "scormcraft-player", style: "{look.style}", "data-scheme": look.scheme, "data-density": look.density,
                ExitedView {}
            }
        };
    }

    rsx! {
        div {
            class: "scormcraft-player",
            style: "{look.style}",
            "data-scheme": look.scheme,
            "data-density": look.density,
            "data-contrast": contrast,
            "data-phone": "{phone}",
            // Not a tab stop (it has no ring to show), but it can hold focus so
            // the arrow keys work from the start and after a panel closes.
            tabindex: "-1",
            autofocus: true,
            // `autofocus` only counts when the page loads; a player mounted
            // later (the studio's slide show) takes focus itself.
            onmounted: move |e| {
                spawn(async move {
                    let _ = e.set_focus(true).await;
                });
            },
            onresize: move |e| {
                if let Ok(size) = e.get_border_box_size() {
                    let narrow = size.width < breakpoint;
                    if *shell_phone.peek() != narrow {
                        shell_phone.set(narrow);
                    }
                }
            },
            onkeydown: move |e| {
                // Escape closes the lightbox, else the layer on top if it is a dialog.
                // Escape the player used goes no further: a page around it
                // (the studio's slide show) would close on it too.
                if e.key() == Key::Escape && ctl.engine.read().state().lightbox.is_some() {
                    e.stop_propagation();
                    ctl.send(Input::CloseLightbox);
                } else if e.key() == Key::Escape {
                    let top = {
                        let eng = ctl.engine.read();
                        let slide = eng.current_slide();
                        eng.state().layers.iter().rev().find(|id| slide.base.layers.iter().any(|l| &l.id == *id && l.is_dialog)).cloned()
                    };
                    if let Some(layer_id) = top {
                        e.stop_propagation();
                        ctl.send(Input::CloseLayer { layer_id });
                    }
                } else if let Some(input) = key_input(e.key()) {
                    ctl.send(input)
                }
            },
            // Behind a dialog nothing can be reached.
            div { class: "scormcraft-chrome", "inert": modal.then_some("true"),
                Bar { region: RegionName::Top, widgets: top }
                div { class: "scormcraft-body",
                    if !phone {
                        SidePanel { region: RegionName::Left }
                    }
                    main { class: "scormcraft-main",
                        div { class: "scormcraft-stagearea",
                            if ctl.engine.read().state().lightbox.is_some() {
                                button {
                                    r#type: "button",
                                    class: "scormcraft-button scormcraft-lightbox-close",
                                    onclick: move |_| ctl.send(Input::CloseLightbox),
                                    {tr("Close")}
                                }
                            }
                            Viewport { stage: course.stage_size, slide_id: slide_id.clone(), transition, phone, has_quiz }
                        }
                        if phone {
                            CaptionsBelow {}
                        }
                        Bar { region: RegionName::Bottom, widgets: bottom }
                    }
                    if !phone {
                        SidePanel { region: RegionName::Right }
                    }
                    Bar { region: RegionName::Overlay, widgets: layout.overlay.widgets.clone() }
                }
            }
            ToastView {}
            if phone {
                if let Some(region) = drawer {
                    DrawerView { region, sheet }
                }
            }
            if let Some(panel) = popup {
                Popup { panel }
            }
            if exit == Exit::Asking {
                ExitDialog {}
            }
            if *ctl.feedback_open.read() {
                FeedbackDialog {}
            }
        }
    }
}

/// A side region on a phone: a drawer from the left, or a sheet from below.
#[component]
fn DrawerView(region: RegionName, sheet: bool) -> Element {
    let ctl = use_context::<Ctl>();
    let mut shell = use_context::<Shell>();
    let layout = shell.layout();
    // A region with nothing to show has no drawer.
    if available(&ctl, &layout.region(region).widgets).is_empty() {
        return rsx! {};
    }
    let class = if sheet { "scormcraft-drawer sheet" } else { "scormcraft-drawer" };
    rsx! {
        div { class: "scormcraft-scrim", onclick: move |_| shell.drawer.set(None) }
        Dialog { label: tr("Course panels"), class, on_close: move |_| shell.drawer.set(None),
            SideContent { region, phone: true }
        }
    }
}

/// "Leave the course?"
#[component]
fn ExitDialog() -> Element {
    let ctl = use_context::<Ctl>();
    let mut shell = use_context::<Shell>();
    rsx! {
        div { class: "scormcraft-scrim", onclick: move |_| shell.exit.set(Exit::Closed) }
        Dialog { label: tr("Leave the course?"), class: "scormcraft-modal", on_close: move |_| shell.exit.set(Exit::Closed),
            h2 { {tr("Leave the course?")} }
            p { {tr("Your progress is saved. Next time you'll pick up right where you left off.")} }
            div { class: "scormcraft-modal-actions",
                button { r#type: "button", class: "scormcraft-button secondary", onclick: move |_| shell.exit.set(Exit::Closed), {tr("Stay")} }
                button {
                    r#type: "button",
                    class: "scormcraft-button",
                    onclick: move |_| {
                        ctl.leave();
                        shell.exit.set(Exit::Left);
                    },
                    {tr("Exit course")}
                }
            }
        }
    }
}

/// What shows once the learner has left.
#[component]
fn ExitedView() -> Element {
    let ctl = use_context::<Ctl>();
    let mut shell = use_context::<Shell>();
    rsx! {
        div { class: "scormcraft-message", role: "status",
            div { class: "scormcraft-exited",
                h1 { {tr("You have left the course")} }
                p { {tr("Your progress is saved. You can close this window.")} }
                // An LMS session ends for good; a course on its own can go on.
                if !ctl.in_lms() {
                    button { r#type: "button", class: "scormcraft-button", onclick: move |_| shell.exit.set(Exit::Closed), {tr("Return to the course")} }
                }
            }
        }
    }
}

/// The subtitle under the slide, on a phone, where it can't cover the slide.
#[component]
fn CaptionsBelow() -> Element {
    let ctl = use_context::<Ctl>();
    let locale = ctl.locale_key();
    let e = ctl.engine.read();
    if !e.has_captions() || !e.captions_on() {
        return rsx! {};
    }
    let text = e.caption_now(&locale).map(|c| c.text.clone()).unwrap_or_default();
    rsx! { div { class: "scormcraft-captions-below", "aria-live": "polite", "aria-atomic": "true", "{text}" } }
}

/// A slide's transition, or its scene's when it has none.
fn slide_transition(course: &Course, slide: &Id) -> Option<SlideTransition> {
    course.scenes.iter().find_map(|scene| {
        let s = scene.slides.iter().find(|s| s.id() == slide)?;
        s.base.transition.clone().or_else(|| scene.transition.clone())
    })
}

/// The slide leaving as `slide_id` comes in by `transition`, until the
/// transition has played. `None` when nothing leaves: the first slide,
/// no transition, or reduced motion.
fn use_leaving(slide_id: &Id, transition: Option<&SlideTransition>) -> Option<Leaving> {
    let env = use_context::<Env>();
    let reduced = try_consume_context::<ReducedMotion>().is_some_and(|r| r.0);
    // The view as it last was, to draw the old slide as it looked.
    let last_view = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(View::default())));
    let seen = last_view.clone();
    use_effect(move || *seen.borrow_mut() = env.view.read().clone());
    // The slide on screen, and the one leaving it.
    let shown = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new((slide_id.clone(), None::<Leaving>))));
    // Bumped when a transition has played, to draw the slide alone again.
    let mut played = use_signal(|| 0u32);
    let _ = played();
    let mut now = shown.borrow_mut();
    if &now.0 != slide_id {
        let leaving = transition.filter(|t| !reduced && t.kind != TransitionType::None && t.duration > 0.0).map(|t| Leaving {
            slide_id: now.0.clone(),
            view: last_view.borrow().clone(),
            kind: t.kind,
            duration_ms: t.duration,
        });
        if let Some(l) = &leaving {
            let (shown, id) = (shown.clone(), l.slide_id.clone());
            scormcraft_platform::after(l.duration_ms as u32 + 50, move || {
                let mut s = shown.borrow_mut();
                if s.1.as_ref().is_some_and(|l| l.slide_id == id) {
                    s.1 = None;
                    drop(s);
                    // The viewport may be gone by now.
                    if let Ok(mut n) = played.try_write() {
                        *n += 1;
                    }
                }
            });
        }
        *now = (slide_id.clone(), leaving);
    }
    now.1.clone()
}

/// For a Morph transition, where the incoming slide's shared blocks were.
fn morph_from(ctl: &Ctl, leaving: Option<&Leaving>, slide_id: &Id) -> Option<MorphFrom> {
    let l = leaving.filter(|l| l.kind == TransitionType::Morph)?;
    let engine = ctl.engine.peek();
    let course = engine.course();
    let old = course.slides().find(|s| s.id() == &l.slide_id)?;
    let new = course.slides().find(|s| s.id() == slide_id)?;
    Some(MorphFrom { blocks: transition::morph(old, new), duration_ms: l.duration_ms })
}

/// How wide a slide is laid out on a phone held upright, in stage pixels.
/// The page is scaled from this to the screen's width, so text designed for
/// the stage stays readable.
const PHONE_WIDTH: f64 = 480.0;

/// Below this, a measured size is a layout still settling, not a screen.
const MIN_PHONE_SIDE: f64 = 200.0;

/// The slide, scaled to fit the space it is given. Each new slide plays
/// its transition as it mounts.
///
/// On a phone held upright, a flow slide is reflowed instead: laid out
/// [`PHONE_WIDTH`] wide, stacked like a web page and scrolled (decision
/// 0004). Other slides keep the stage's shape.
///
/// The question and results panels float over the slide, except on a
/// reflowed page, where they follow it.
#[component]
fn Viewport(stage: StageSize, slide_id: Id, transition: Option<SlideTransition>, phone: bool, has_quiz: bool) -> Element {
    let ctl = use_context::<Ctl>();
    // Peeked, not read: the slide is the `slide_id` prop, and reading the
    // engine would re-render this on every clock tick.
    let engine = ctl.engine.peek();
    let slide = engine.course().slides().find(|s| s.id() == &slide_id);
    let results = slide.is_some_and(|s| matches!(s.kind, scormcraft_core::schema::SlideKind::Results { .. }));
    let reflows = slide.is_some_and(scormcraft_render::flow::reflows);
    // Questions placed on the slide are asked there, not in the panel.
    let panel = has_quiz && engine.slide_questions().iter().any(|q| q.base.placement.is_none());
    drop(engine);
    let mut scale = use_signal(|| 1.0f64);
    // Where a pointer went down, for telling a swipe: client px and ms.
    let mut swipe_from = use_signal(|| None::<(f64, f64, f64)>);
    let swipe_down = move |e: PointerEvent| {
        let p = e.client_coordinates();
        swipe_from.set(Some((p.x, p.y, scormcraft_platform::epoch_ms())));
    };
    // A page that scrolls takes vertical drags for itself.
    let vertical = !(phone && reflows);
    let swipe_up = move |e: PointerEvent| {
        let Some((x, y, t)) = swipe_from.take() else { return };
        let p = e.client_coordinates();
        if let Some(direction) = swipe(p.x - x, p.y - y, scormcraft_platform::epoch_ms() - t, vertical) {
            ctl.send(Input::Swipe { direction });
        }
    };
    // The slide leaving, kept on screen while the transition plays.
    let leaving = use_leaving(&slide_id, transition.as_ref());
    // The space the slide is given, in px.
    let mut area = use_signal(|| (0.0f64, 0.0f64));
    let (w, h) = area();
    if phone && reflows && h > w && w >= MIN_PHONE_SIDE {
        let scale = w / PHONE_WIDTH;
        // A page with a panel after it is only as tall as its content, so the
        // panel isn't a screen away.
        let min_height = if has_quiz || results { 0.0 } else { h / scale };
        return rsx! {
            div {
                class: "scormcraft-viewport reflow",
                // Which slide is on show, for a review copy's comment layer.
                "data-slide-id": "{slide_id}",
                // Starts a waiting "on click" animation step; otherwise nothing.
                onclick: move |_| ctl.send(Input::Continue),
                onpointerdown: swipe_down,
                onpointerup: swipe_up,
                onresize: move |e| {
                    if let Ok(size) = e.get_content_box_size() {
                        area.set((size.width, size.height));
                    }
                },
                // In a list so a new key mounts a new page: a lone keyed child
                // would keep the old one, and its old size.
                for key in [format!("{slide_id}-{}-{}", min_height.round(), (scale * 1000.0).round())] {
                    PhonePage { key: "{key}", slide_id: slide_id.clone(), transition: transition.clone(), scale, min_height }
                }
                if has_quiz {
                    QuizPanel { key: "{slide_id}", all: true }
                }
                ResultsPanel {}
            }
        };
    }
    rsx! {
        div {
            class: "scormcraft-viewport",
            "data-slide-id": "{slide_id}",
            // Starts a waiting "on click" animation step; otherwise nothing.
            onclick: move |_| ctl.send(Input::Continue),
            onpointerdown: swipe_down,
            onpointerup: swipe_up,
            onresize: move |e| {
                if let Ok(size) = e.get_content_box_size() {
                    area.set((size.width, size.height));
                    let s = (size.width / stage.width as f64).min(size.height / stage.height as f64);
                    scale.set(s.max(0.1));
                }
            },
            div {
                class: "scormcraft-scaler",
                style: "width:{stage.width as f64 * scale()}px;height:{stage.height as f64 * scale()}px;",
                div {
                    style: "position:relative;transform:scale({scale()});transform-origin:0 0;width:{stage.width}px;height:{stage.height}px;overflow:hidden;",
                    // In lists so a new key mounts a new slide, which plays its
                    // transition: a lone keyed child would keep the old one.
                    for l in leaving.clone() {
                        Outgoing { key: "leaving-{l.slide_id}", leaving: l }
                    }
                    for id in [slide_id.clone()] {
                        Incoming {
                            key: "{id}",
                            slide_id: id.clone(),
                            class: transition.as_ref().map(|t| moves(t.kind).enter).unwrap_or(""),
                            duration_ms: transition.as_ref().map(|t| t.duration).unwrap_or(0.0),
                            morph: morph_from(&ctl, leaving.as_ref(), &id),
                        }
                    }
                    if !phone {
                        SubtitleOverlay {}
                    }
                }
            }
        }
        if panel {
            QuizPanel { key: "{slide_id}", all: false }
        }
        ResultsPanel {}
    }
}

/// A reflowed slide: laid out [`PHONE_WIDTH`] wide and at least
/// `min_height` tall, scaled by `scale` to the screen. Mounted afresh for
/// each slide and size, which is when its [`Reflow`] is provided.
#[component]
fn PhonePage(slide_id: Id, transition: Option<SlideTransition>, scale: f64, min_height: f64) -> Element {
    use_context_provider(|| Reflow { width: PHONE_WIDTH, min_height });
    // The page's height before scaling, which grows with the slide.
    let mut page = use_signal(|| min_height);
    rsx! {
        div {
            class: "scormcraft-scaler",
            style: "width:{PHONE_WIDTH * scale}px;height:{page() * scale}px;",
            div {
                style: "position:relative;transform:scale({scale});transform-origin:0 0;width:{PHONE_WIDTH}px;",
                onresize: move |e| {
                    if let Ok(size) = e.get_border_box_size() {
                        page.set(size.height.max(min_height));
                    }
                },
                div {
                    key: "{slide_id}",
                    class: transition.as_ref().map(|t| moves(t.kind).enter).unwrap_or(""),
                    style: "animation-duration:{transition.as_ref().map(|t| t.duration).unwrap_or(0.0)}ms;",
                    Stage { slide_id: slide_id.clone() }
                }
            }
        }
    }
}

/// The subtitle at the slide clock, when the learner has them on.
#[component]
fn SubtitleOverlay() -> Element {
    let ctl = use_context::<Ctl>();
    let locale = ctl.locale_key();
    let e = ctl.engine.read();
    if !e.has_captions() {
        return rsx! {};
    }
    let text = if e.captions_on() { e.caption_now(&locale).map(|c| c.text.clone()) } else { None };
    let style = e.course().player.as_ref().map(|p| p.caption_style.clone()).unwrap_or_default();
    drop(e);
    rsx! { Captions { text, style } }
}

#[component]
fn ToastView() -> Element {
    let mut ctl = use_context::<Ctl>();
    let Some(t) = ctl.toast.read().clone() else { return rsx! {} };
    let kind = match t.style {
        FeedbackStyle::Success => "success",
        FeedbackStyle::Error => "error",
        FeedbackStyle::Info => "info",
    };
    rsx! {
        div { class: "scormcraft-toast scormcraft-toast-{kind}", role: "status", onkeydown: activation_stays_here,
            span { "{t.text}" }
            button { r#type: "button", "aria-label": tr("Dismiss"), onclick: move |_| ctl.toast.set(None), "×" }
        }
    }
}

#[component]
fn ResultsPanel() -> Element {
    let ctl = use_context::<Ctl>();
    let engine = ctl.engine.read();
    let scormcraft_core::schema::SlideKind::Results { show_score, show_pass_fail, retry_allowed, max_retries, .. } =
        engine.current_slide().kind.clone()
    else {
        return rsx! {};
    };
    let score = engine.score();
    let passed = engine.state().passed;
    let retries_left = max_retries.saturating_sub(engine.state().retries);
    drop(engine);
    // A results slide that draws its own score has nothing to add.
    if !show_score && !show_pass_fail && !(retry_allowed && retries_left > 0 && passed != Some(true)) {
        return rsx! {};
    }
    rsx! {
        div { class: "scormcraft-results", role: "region", "aria-label": tr("Results"), onkeydown: activation_stays_here,
            if show_score {
                if let Some(s) = score {
                    div { class: "scormcraft-score", "{s.round()}%" }
                } else {
                    div { class: "scormcraft-score", {tr("No scored questions")} }
                }
            }
            if show_pass_fail {
                match passed {
                    Some(true) => rsx! { div { class: "scormcraft-pass", {tr("Passed")} } },
                    Some(false) => rsx! { div { class: "scormcraft-fail", {tr("Not passed")} } },
                    None => rsx! {},
                }
            }
            if retry_allowed && retries_left > 0 && passed != Some(true) {
                button { r#type: "button", class: "scormcraft-button", onclick: move |_| ctl.send(Input::Retry),
                    {trf!("Retry ({count} left)", count = retries_left)}
                }
            }
        }
    }
}
