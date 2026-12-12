//! The player state machine.
//!
//! [`Player::handle`] takes one [`Input`] and returns the [`Effect`]s the
//! caller must carry out. All state lives in [`PlayerState`], which
//! serialises for resume (SCORM suspend data, xAPI state).
//!
//! Rules this engine defines:
//! - **Forward gating.** Next requires the current slide's completion rule
//!   in linear and locked courses, or when the slide sets `allowSkip: false`.
//!   A slide's `allowSkip: true` always permits skipping.
//! - **Trigger navigation** (goToSlide, goToScene, next/prev actions) is the
//!   author's intent and bypasses learner gating and navigation locks.
//! - **Cascades.** Actions can raise further events (setVariable fires
//!   variableChange triggers). Cascades stop at [`MAX_CASCADE`] levels, and
//!   one input runs at most [`MAX_CHAIN_ACTIONS`] actions.
//!   After an action navigates, the rest of that event's actions are skipped.
//! - **Button and hotspot actions.** Clicking a block runs its click
//!   triggers first, then its own `action` as if it were one more trigger
//!   action (so it navigates, opens, shows like the equivalent trigger
//!   action), unless a trigger already navigated or the block is disabled.
//!   A target that can't be followed is refused as `UnknownTarget`.
//! - **Pointer states.** A block with a `hover` (or `down`) state shows it
//!   while the pointer is over (or pressing) it, if it is resting in its
//!   initial state. This is not saved: it follows the pointer.
//! - **Selected and visited.** Clicking a block with a `selected` state
//!   toggles it; one with a `visited` state keeps it after the first click.
//!   This happens before the click's triggers run, so they can test it.
//! - **Layer revisit.** A layer set to `resume` comes back as it was when
//!   the learner left the slide (shown or hidden, and its blocks' states);
//!   one set to `reset` starts from its authored visibility every visit.
//! - **Score** covers every assessable item on the route, answered or not.
//!   `course.scoring` is authoritative for pass/fail.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use scormcraft_core::schema::{
    Block, CompletionConfig, Course, CourseCompletionRule, FeedbackStyle, LinkTarget, LocalizedString,
    CaptionCue, NavDirection, NavigationMode, Question, RuleCombinator, ScalarValue, ScoringMode, Slide,
    LayerRevisit, PathRun, SlideCompletionRule, SlideKind, SlideLayer, SlideRevisit, StateCondition, SwipeDirection, Timeline, TriggerAction, TriggerEvent,
    VariableScope,
};
use scormcraft_core::{Id, LocaleKey, MediaSrc};
use serde::{Deserialize, Serialize};

use scormcraft_core::schema::{BlockChoice, FreeformInteraction};
use crate::grade::{grade_freeform, grade_question, Answer, Grade, GradeError};
use crate::interact::{builtin_action, clicked_state, shown_state, Pointer};
use crate::route::{next_position, route, Outline};
use crate::vars::Variables;

/// Maximum depth of trigger cascades.
pub const MAX_CASCADE: usize = 8;
/// Most trigger actions one input may run, however many events they raise.
/// Past it the chain is stopped and [`Effect::TriggerLimit`] is raised, so a
/// course whose triggers feed each other cannot hang the player.
pub const MAX_CHAIN_ACTIONS: usize = 1_000;

/// One input checks at most this many object-state conditions. They cost a
/// lookup each, so the limit is higher than the one for actions.
pub const MAX_CHAIN_CONDITIONS: usize = 20_000;

// ---------------------------------------------------------------------------
// Inputs and effects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Input {
    Start,
    Next,
    /// A click on the slide: starts the click step being waited for, if any.
    Continue,
    Prev,
    /// The learner picked a slide from the menu or seekbar.
    GoToSlide { slide_id: Id },
    Click { block_id: Id },
    /// The pointer moved onto a block.
    Hover { block_id: Id },
    /// The pointer left a block.
    Leave { block_id: Id },
    /// The pointer was pressed on a block.
    PointerDown { block_id: Id },
    /// The pointer was released (anywhere).
    PointerUp { block_id: Id },
    MediaEnded { block_id: Id },
    DragDrop { source_id: Id, target_id: Id },
    KeyPress { key: String },
    Swipe { direction: SwipeDirection },
    /// Time passed, in milliseconds.
    Tick { ms: f64 },
    /// Answer a question (by question id) or the slide's freeform
    /// interaction (by slide id).
    Submit { id: Id, answer: Answer },
    /// A control bound to a variable (slider, dial) changed.
    SetVariable { variable_id: Id, value: ScalarValue },
    /// Retake the assessment from the results slide.
    Retry,
    /// Go to the remediation slide of a question the learner last answered
    /// wrong. The author chose the route, so the course's navigation rules
    /// don't stop it, as with a trigger's jump.
    Remediate { question_id: Id },
    /// The learner turned subtitles on or off.
    SetCaptions { on: bool },
    /// The learner paused the slide's timeline.
    Pause,
    /// The learner resumed it.
    Resume,
    /// The learner replayed the slide from its start.
    Replay,
    /// The learner closed a layer with the player's own close control.
    CloseLayer { layer_id: Id },
    /// The learner closed the lightbox.
    CloseLightbox,
    /// The learner jumped to a time on the slide's timeline, in ms (a
    /// transcript line, the seekbar).
    Seek { ms: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// The current slide's completion rule isn't met yet.
    SlideIncomplete,
    /// A trigger locked navigation in this direction.
    Locked,
    /// The course or slide doesn't allow going back.
    BackNotAllowed,
    /// In a locked course, only visited slides can be revisited.
    NotVisited,
    /// The scene is locked until the previous scene is complete.
    SceneLocked,
    AtStart,
    AtEnd,
    NoAttemptsLeft,
    RetryNotAllowed,
    UnknownTarget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Effect {
    SlideEntered { slide_id: Id, revisit: bool },
    SlideExited { slide_id: Id },
    LayerShown { layer_id: Id },
    LayerHidden { layer_id: Id },
    BlockState { block_id: Id, state: String },
    AddClass { block_id: Id, class_name: String },
    PlayMedia { block_id: Id },
    PauseMedia { block_id: Id },
    StopMedia { block_id: Id },
    PlayAudio { src: MediaSrc },
    OpenUrl { url: String, new_tab: bool },
    Feedback { message: LocalizedString, style: FeedbackStyle },
    VariableChanged { variable_id: Id, value: ScalarValue },
    NavLockChanged { forward: bool, back: bool },
    TimelinePaused,
    TimelineResumed,
    TimelineRestarted,
    Graded { id: Id, grade: Grade, attempts: u32, attempts_left: Option<u32> },
    /// The answer couldn't be graded (nothing selected, wrong shape).
    AnswerRejected { id: Id, incomplete: bool },
    /// Course status changed. `score` is 0..=100, if anything is assessed.
    Status { completed: bool, passed: Option<bool>, score: Option<f64> },
    Refused { reason: Refusal },
    /// A Submit on a question slide: the host submits the answers entered
    /// so far, which only it holds (as [`Input::Submit`]s).
    SubmitAnswers,
    /// An Exit course action: the host ends the session (see
    /// [`TriggerAction::ExitCourse`]).
    ExitCourse,
    /// One input ran [`MAX_CHAIN_ACTIONS`] trigger actions and the chain was
    /// stopped. The slide is the one whose triggers were running.
    TriggerLimit { slide_id: Id },
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NavLock {
    pub forward: bool,
    pub back: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerRecord {
    pub attempts: u32,
    pub grade: Grade,
}

/// Everything needed to resume a learner where they left off.
///
/// This is the resume format (SCORM suspend data, xAPI state), which an LMS
/// keeps for as long as an enrolment lasts, across republished versions of
/// the course. No surface persists it yet, so it can still change; before
/// the first export ships, note that:
/// - `position` and `history` are flat indices in document order, so a
///   learner resuming after slides were inserted or reordered lands on a
///   different slide. Everything else is keyed by id.
/// - `rng` is a full `u64`. JavaScript (an LMS wrapper, an xAPI tool) holds
///   numbers above 2^53 inexactly, so a round trip through it changes
///   later draws.
/// - There is no version field. Every field defaults, so older saves decode,
///   but a change of meaning can't be detected.
/// - The JSON grows with every id visited or answered; SCORM 1.2 allows
///   4096 characters of suspend data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerState {
    pub started: bool,
    /// Flat slide position (document order).
    pub position: usize,
    pub history: Vec<usize>,
    pub visited: BTreeSet<Id>,
    pub completed_slides: BTreeSet<Id>,
    pub variables: Variables,
    pub answers: BTreeMap<Id, AnswerRecord>,
    /// Set while the learner goes back over an answered quiz.
    #[serde(default)]
    pub reviewing: bool,
    pub block_states: BTreeMap<Id, String>,
    pub classes: BTreeMap<Id, BTreeSet<String>>,
    /// Visible layers on the current slide, in the order shown.
    pub layers: Vec<Id>,
    pub nav_lock: NavLock,
    /// Questions drawn for each quiz-pool slide.
    pub draws: BTreeMap<Id, Vec<Id>>,
    pub retries: u32,
    pub completed: bool,
    pub passed: Option<bool>,
    pub total_ms: f64,
    // Current slide's timeline and interaction state.
    /// Time spent on the slide, whatever the timeline is doing.
    pub dwell_ms: f64,
    /// Timeline position.
    pub slide_ms: f64,
    pub paused: bool,
    pub ended: bool,
    pub since_end_ms: f64,
    /// The learner's subtitle choice; `None` follows the course's
    /// `showCaptions`. Kept across slides.
    pub captions: Option<bool>,
    pub layer_ms: BTreeMap<Id, f64>,
    /// Whether each `resume` layer was shown when the learner last left its
    /// slide, for when they come back.
    pub layer_memory: BTreeMap<Id, bool>,
    pub fired_once: BTreeSet<Id>,
    pub media_done: BTreeSet<Id>,
    /// The clock of triggered motion paths, in ms. It runs only while a path
    /// is moving, so it is left where it was once they have all finished.
    pub path_ms: f64,
    /// Runs of motion paths started by a `moveAlongPath` action, by path id.
    pub path_runs: BTreeMap<Id, PathRun>,
    /// Set while a slide shows in a lightbox: where the learner was on the
    /// slide the lightbox opened over, to go back to when it closes.
    pub lightbox: Option<Suspended>,
    pub rng: u64,
}

/// A slide left for a lightbox: its place and how its timeline and layers
/// stood. Object states and variables are not here; they carry on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Suspended {
    pub position: usize,
    pub layers: Vec<Id>,
    pub layer_ms: BTreeMap<Id, f64>,
    pub dwell_ms: f64,
    pub slide_ms: f64,
    pub paused: bool,
    pub ended: bool,
    pub since_end_ms: f64,
    pub media_done: BTreeSet<Id>,
    pub fired_once: BTreeSet<Id>,
    pub path_ms: f64,
    pub path_runs: BTreeMap<Id, PathRun>,
    pub nav_lock: NavLock,
}

// ---------------------------------------------------------------------------
// Player
// ---------------------------------------------------------------------------

pub struct Player {
    course: Arc<Course>,
    outline: Outline,
    state: PlayerState,
    /// Blocks the pointer is on. Follows the pointer, so it isn't saved.
    pointer: BTreeMap<Id, Pointer>,
    /// Trigger actions run since the current input began.
    chain_actions: usize,
    /// State conditions checked by the current input.
    chain_conditions: usize,
    /// The chain limit was hit during the current input.
    chain_stopped: bool,
}

/// A pending trigger event plus the cascade depth it was raised at.
type Queue = VecDeque<(TriggerEvent, usize)>;

impl Player {
    /// A fresh player. `seed` drives quiz-pool draws, so equal seeds give
    /// equal draws.
    pub fn new(course: Arc<Course>, seed: u64) -> Self {
        let outline = Outline::new(&course);
        let state = PlayerState { variables: Variables::new(&course.variables), rng: seed | 1, ..Default::default() };
        let mut p = Self { course, outline, state, pointer: BTreeMap::new(), chain_actions: 0, chain_conditions: 0, chain_stopped: false };
        p.draw_pools();
        p
    }

    /// Resume from saved state. Saved values that no longer fit the course
    /// (a deleted slide or variable) are dropped.
    pub fn resume(course: Arc<Course>, saved: PlayerState) -> Self {
        let mut p = Self::new(course, saved.rng);
        let vars = saved.variables.clone();
        let fresh_draws = std::mem::take(&mut p.state.draws);
        p.state = PlayerState { variables: p.state.variables.clone(), ..saved };
        p.state.variables.restore(vars);
        // Pool slides added since the save have no draw yet; keep saved draws
        // for the rest so a learner's questions don't change on resume.
        for (slide, drawn) in fresh_draws {
            p.state.draws.entry(slide).or_insert(drawn);
        }
        // xorshift never leaves 0, so a missing or zeroed seed must not stick.
        p.state.rng |= 1;
        if p.state.position >= p.outline.len() {
            p.state.position = 0;
        }
        p.state.history.retain(|&h| h < p.outline.len());
        // A lightbox saved over a slide the course no longer has has nowhere to go back to.
        if p.state
            .lightbox
            .as_ref()
            .is_some_and(|away| away.position >= p.outline.len())
        {
            p.state.lightbox = None;
        }
        p
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    pub fn course(&self) -> &Course {
        &self.course
    }

    pub fn current_slide(&self) -> &Slide {
        self.slide_at(self.state.position)
    }

    fn slide_at(&self, pos: usize) -> &Slide {
        let (s, l) = self.outline.slot(pos);
        &self.course.scenes[s].slides[l]
    }

    /// The state a block is shown in: the one a trigger or its initial state
    /// gives it, or its hover or down state while the pointer is on it.
    pub fn block_state<'a>(&'a self, block: &'a Block) -> &'a str {
        let base = self.state.block_states.get(block.id()).map(String::as_str).unwrap_or(&block.base.initial_state);
        shown_state(block, base, self.pointer.get(block.id()).copied())
    }

    /// Every block's shown state that differs from its initial state, for
    /// painting: [`PlayerState::block_states`] with the pointer's states on top.
    pub fn block_states(&self) -> BTreeMap<Id, String> {
        let mut states = self.state.block_states.clone();
        for id in self.pointer.keys() {
            if let Some(block) = self.find_block(id) {
                states.insert(id.clone(), self.block_state(block).to_owned());
            }
        }
        states
    }

    /// The groups on the current slide that hold `id`, innermost first;
    /// disabled ones are left out, as a disabled block can't be clicked.
    fn groups_around(&self, id: &Id) -> Vec<Id> {
        let mut found: Vec<(usize, Id)> = Vec::new();
        for b in self.current_slide().all_blocks() {
            if !matches!(b.kind, scormcraft_core::schema::BlockKind::Group { .. }) || b.id() == id || self.block_state(b) == "disabled" {
                continue;
            }
            let (mut size, mut holds) = (0usize, false);
            b.walk(&mut |x| {
                size += 1;
                holds |= x.id() == id;
            });
            if holds {
                found.push((size, b.id().clone()));
            }
        }
        found.sort_by_key(|(size, _)| *size);
        found.into_iter().map(|(_, g)| g).collect()
    }

    fn find_block(&self, id: &Id) -> Option<&Block> {
        self.current_slide().all_blocks().into_iter().find(|b| b.id() == id)
    }

    /// Questions the current slide asks.
    pub fn slide_questions(&self) -> Vec<&Question> {
        self.questions_on(self.current_slide())
    }

    fn questions_on<'a>(&'a self, slide: &'a Slide) -> Vec<&'a Question> {
        match &slide.kind {
            SlideKind::Quiz { question } => vec![question],
            SlideKind::QuizPool { pool_id } => {
                let Some(pool) = self.course.question_pools.iter().find(|p| &p.id == pool_id) else { return vec![] };
                let drawn = self.state.draws.get(slide.id()).cloned().unwrap_or_default();
                drawn.iter().filter_map(|q| pool.questions.iter().find(|x| &x.base.id == q)).collect()
            }
            _ => vec![],
        }
    }

    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        let mut fx = Vec::new();
        let mut queue: Queue = VecDeque::new();
        self.chain_actions = 0;
        self.chain_conditions = 0;
        self.chain_stopped = false;
        match input {
            Input::Start => {
                if !self.state.started {
                    self.state.started = true;
                    self.enter(self.state.position, 0, &mut fx, &mut queue);
                }
            }
            Input::Next if self.click_step(&mut fx) => {}
            Input::Continue => {
                if self.waiting_for_click() {
                    self.set_paused(false, &mut fx);
                }
            }
            Input::Next => {
                self.close_lightbox(&mut fx);
                match self.learner_next() {
                    Ok(pos) => {
                        if !self.button_triggers(TriggerEvent::NextButton, &mut fx, &mut queue) {
                            self.go(pos, true, 0, &mut fx, &mut queue)
                        }
                    }
                    Err(r) => fx.push(Effect::Refused { reason: r }),
                }
            }
            Input::Prev => {
                self.close_lightbox(&mut fx);
                match self.learner_prev() {
                    Ok(pos) => {
                        if !self.button_triggers(TriggerEvent::PrevButton, &mut fx, &mut queue) {
                            self.state.history.pop();
                            self.go(pos, false, 0, &mut fx, &mut queue)
                        }
                    }
                    Err(r) => fx.push(Effect::Refused { reason: r }),
                }
            }
            Input::Remediate { question_id } => match self.remediation(&question_id).cloned() {
                Some(slide_id) => {
                    let pos = self.outline.position(&slide_id);
                    self.go_or_refuse(pos, 0, &mut fx, &mut queue);
                }
                None => fx.push(Effect::Refused { reason: Refusal::UnknownTarget }),
            },
            Input::GoToSlide { slide_id } => {
                self.close_lightbox(&mut fx);
                match self.learner_seek(&slide_id) {
                    Ok(pos) => self.go(pos, true, 0, &mut fx, &mut queue),
                    Err(r) => fx.push(Effect::Refused { reason: r }),
                }
            }
            Input::Click { block_id } => self.click(block_id, &mut fx, &mut queue),
            Input::Hover { block_id } => {
                self.set_pointer(&block_id, Some(Pointer::Over), &mut fx, &mut queue);
                queue.push_back((TriggerEvent::Hover { target_id: block_id }, 0));
            }
            Input::Leave { block_id } => self.set_pointer(&block_id, None, &mut fx, &mut queue),
            Input::PointerDown { block_id } => self.set_pointer(&block_id, Some(Pointer::Down), &mut fx, &mut queue),
            Input::PointerUp { block_id } => {
                if self.pointer.get(&block_id) == Some(&Pointer::Down) {
                    self.set_pointer(&block_id, Some(Pointer::Over), &mut fx, &mut queue);
                }
            }
            Input::MediaEnded { block_id } => {
                self.state.media_done.insert(block_id.clone());
                queue.push_back((TriggerEvent::MediaComplete { object_id: block_id }, 0));
            }
            Input::DragDrop { source_id, target_id } => queue.push_back((TriggerEvent::DragDrop { source_id, target_id }, 0)),
            Input::KeyPress { key } => queue.push_back((TriggerEvent::KeyPress { key }, 0)),
            Input::Swipe { direction } => queue.push_back((TriggerEvent::Swipe { direction }, 0)),
            Input::Tick { ms } => self.tick(ms.max(0.0), &mut fx, &mut queue),
            Input::Submit { id, answer } => self.submit(id, answer, &mut fx, &mut queue),
            Input::SetVariable { variable_id, value } => {
                if self.state.variables.set(&variable_id, value.clone()) {
                    fx.push(Effect::VariableChanged { variable_id: variable_id.clone(), value });
                    queue.push_back((TriggerEvent::VariableChange { variable_id }, 0));
                }
            }
            Input::Retry => self.retry(&mut fx, &mut queue),
            Input::SetCaptions { on } => self.state.captions = Some(on),
            Input::Pause => self.set_paused(true, &mut fx),
            Input::Resume => self.set_paused(false, &mut fx),
            Input::Replay => self.restart_timeline(&mut fx),
            Input::Seek { ms } => self.seek(ms),
            Input::CloseLayer { layer_id } => self.hide_layer(&layer_id, &mut fx),
            Input::CloseLightbox => self.close_lightbox(&mut fx),
        }
        self.run_triggers(&mut queue, &mut fx);
        self.update_slide_completion();
        self.update_status(&mut fx);
        fx
    }

    // -----------------------------------------------------------------------
    // Pointer
    // -----------------------------------------------------------------------

    /// A click: the block's click triggers, then its own button or hotspot
    /// action unless a trigger already navigated.
    /// Whether a click on this block is meant for it: it, or a group around
    /// it, has a click trigger, or it is a control.
    fn takes_clicks(&self, block_id: &Id, groups: &[Id]) -> bool {
        use scormcraft_core::schema::BlockKind as K;
        let control = self.find_block(block_id).is_some_and(|b| {
            matches!(b.kind, K::Button { .. } | K::Hotspot { .. } | K::Video { .. } | K::Audio { .. } | K::Embed { .. } | K::Slider { .. } | K::Dial { .. } | K::ScrollPanel { .. })
        });
        control
            || self.current_slide().base.triggers.iter().any(|t| {
                t.enabled && matches!(&t.event, TriggerEvent::Click { target_id } if target_id == block_id || groups.contains(target_id))
            })
    }

    /// A click on a choice of the slide's pick-one or pick-many question
    /// (on the object itself or on something in it) selects it; picking one
    /// unpicks the others. `false` when the click was not on a choice.
    fn pick(&mut self, block_id: &Id, fx: &mut Vec<Effect>, queue: &mut Queue) -> bool {
        let slide = self.current_slide();
        let (choices, one) = match &slide.base.freeform_interaction {
            Some(FreeformInteraction::PickOne { choices }) => (choices, true),
            Some(FreeformInteraction::PickMany { choices }) => (choices, false),
            _ => return false,
        };
        let ids: Vec<Id> = choices.iter().map(|c| c.block_id.clone()).collect();
        let answered = self.state.answers.contains_key(slide.id());
        let around = self.groups_around(block_id);
        let Some(chosen) = std::iter::once(block_id).chain(&around).find(|id| ids.contains(id)).cloned() else { return false };
        // The answer is in: the picks stay as they were graded.
        if answered {
            return true;
        }
        let picked = |e: &Self, id: &Id| e.state.block_states.get(id).is_some_and(|s| s == "selected");
        let mut changes = Vec::new();
        if one {
            changes.extend(ids.iter().filter(|id| **id != chosen && picked(self, id)).map(|id| (id.clone(), false)));
            changes.push((chosen.clone(), true));
        } else {
            changes.push((chosen.clone(), !picked(self, &chosen)));
        }
        for (id, on) in changes {
            let Some(b) = self.find_block(&id) else { continue };
            let state = if on { "selected".to_owned() } else { b.base.initial_state.clone() };
            let visited = on && b.base.states.iter().any(|s| s.name == "visited");
            self.state.block_states.insert(id.clone(), state.clone());
            fx.push(Effect::BlockState { block_id: id.clone(), state: state.clone() });
            queue.push_back((TriggerEvent::StateChange { target_id: id.clone(), state: Some(state) }, 0));
            // It shows as selected, but has been visited too.
            if visited {
                queue.push_back((TriggerEvent::StateChange { target_id: id, state: Some("visited".to_owned()) }, 0));
            }
        }
        true
    }

    fn click(&mut self, block_id: Id, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let was_pick = self.pick(&block_id, fx, queue);
        let (action, clicked) = match self.find_block(&block_id) {
            Some(b) if self.block_state(b) != "disabled" => {
                let base = self.state.block_states.get(b.id()).map(String::as_str).unwrap_or(&b.base.initial_state);
                (builtin_action(b), clicked_state(b, base))
            }
            _ => (None, None),
        };
        if let Some(state) = clicked.filter(|_| !was_pick) {
            self.state.block_states.insert(block_id.clone(), state);
            if let Some(b) = self.find_block(&block_id) {
                let shown = self.block_state(b).to_owned();
                fx.push(Effect::BlockState { block_id: block_id.clone(), state: shown.clone() });
                queue.push_back((TriggerEvent::StateChange { target_id: block_id.clone(), state: Some(shown) }, 0));
            }
        }
        // A click on something in a group is a click on the group too (a
        // year marker made of a label and a line, clicked on its label),
        // innermost group first, as in Storyline.
        let groups = self.groups_around(&block_id);
        // As in PowerPoint, clicking an object with nothing of its own to do
        // starts the step the slide is waiting on.
        let reveals = action.is_none() && self.waiting_for_click() && !self.takes_clicks(&block_id, &groups);
        queue.push_back((TriggerEvent::Click { target_id: block_id }, 0));
        for g in groups {
            queue.push_back((TriggerEvent::Click { target_id: g }, 0));
        }
        let before = fx.len();
        self.run_triggers(queue, fx);
        if fx[before..].iter().any(|e| matches!(e, Effect::SlideEntered { .. })) {
            return;
        }
        if reveals {
            self.set_paused(false, fx);
        }
        match action {
            Some(Ok(action)) => {
                self.act(&action, 0, fx, queue);
            }
            Some(Err(reason)) => fx.push(Effect::Refused { reason }),
            None => {}
        }
    }

    /// Record where the pointer is on a block and report its new state if
    /// that changed what the block shows. Blocks not on the slide are ignored.
    fn set_pointer(&mut self, id: &Id, to: Option<Pointer>, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let Some(block) = self.find_block(id) else { return };
        let before = self.block_state(block).to_owned();
        match to {
            Some(p) => self.pointer.insert(id.clone(), p),
            None => self.pointer.remove(id),
        };
        let Some(block) = self.find_block(id) else { return };
        let after = self.block_state(block);
        if after != before {
            let state = after.to_owned();
            fx.push(Effect::BlockState { block_id: id.clone(), state: state.clone() });
            queue.push_back((TriggerEvent::StateChange { target_id: id.clone(), state: Some(state) }, 0));
        }
    }

    // -----------------------------------------------------------------------
    // Navigation
    // -----------------------------------------------------------------------

    fn route(&self) -> Vec<usize> {
        route(&self.course, &self.outline, &self.state.variables)
    }

    fn forward_gated(&self, slide: &Slide) -> bool {
        match slide.base.navigation.as_ref().and_then(|n| n.allow_skip) {
            Some(skip) => !skip,
            None => self.course.navigation.mode != NavigationMode::Free,
        }
    }

    fn learner_next(&self) -> Result<usize, Refusal> {
        let slide = self.current_slide();
        if self.state.nav_lock.forward {
            return Err(Refusal::Locked);
        }
        if self.forward_gated(slide) && !self.slide_complete(slide) {
            return Err(Refusal::SlideIncomplete);
        }
        let next = next_position(&self.route(), &self.outline, self.state.position).ok_or(Refusal::AtEnd)?;
        self.check_scene_unlocked(next)?;
        Ok(next)
    }

    fn learner_prev(&self) -> Result<usize, Refusal> {
        let slide = self.current_slide();
        let allowed = slide
            .base
            .navigation
            .as_ref()
            .and_then(|n| n.allow_back)
            .unwrap_or(self.course.navigation.allow_back);
        if !allowed {
            return Err(Refusal::BackNotAllowed);
        }
        if self.state.nav_lock.back {
            return Err(Refusal::Locked);
        }
        self.state.history.last().copied().ok_or(Refusal::AtStart)
    }

    fn learner_seek(&self, slide_id: &Id) -> Result<usize, Refusal> {
        let pos = self.outline.position(slide_id).ok_or(Refusal::UnknownTarget)?;
        if self.state.visited.contains(slide_id) {
            return Ok(pos);
        }
        match self.course.navigation.mode {
            NavigationMode::Locked => Err(Refusal::NotVisited),
            NavigationMode::Linear => {
                // Only the next slide, and only once this one is done.
                if Some(pos) != next_position(&self.route(), &self.outline, self.state.position) {
                    return Err(Refusal::NotVisited);
                }
                self.learner_next()
            }
            NavigationMode::Free => {
                self.check_scene_unlocked(pos)?;
                Ok(pos)
            }
        }
    }

    /// A locked scene opens once every slide of the previous scene is done.
    fn check_scene_unlocked(&self, pos: usize) -> Result<(), Refusal> {
        let (si, _) = self.outline.slot(pos);
        if si == 0 || !self.course.scenes[si].locked || self.outline.slot(self.state.position).0 == si {
            return Ok(());
        }
        let prev = &self.course.scenes[si - 1];
        if prev.slides.iter().all(|s| self.state.completed_slides.contains(s.id())) {
            Ok(())
        } else {
            Err(Refusal::SceneLocked)
        }
    }

    /// Leave the current slide for `pos`. Pending events for the old slide
    /// are discarded; the new slide's `SlideStart` is queued at `depth`.
    fn go(&mut self, pos: usize, push_history: bool, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let from = self.state.position;
        let mut end: Queue = VecDeque::from([(TriggerEvent::SlideEnd, depth)]);
        self.run_triggers(&mut end, fx);
        if self.state.position != from {
            // A slideEnd trigger navigated elsewhere; that wins.
            queue.clear();
            return;
        }
        if push_history {
            self.state.history.push(from);
        }
        fx.push(Effect::SlideExited { slide_id: self.current_slide().id().clone() });
        self.remember_layers();
        queue.clear();
        self.enter(pos, depth, fx, queue);
    }

    fn enter(&mut self, pos: usize, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) {
        self.state.position = pos;
        let slide = self.slide_at(pos).clone();
        let revisit = self.state.visited.contains(slide.id());

        let s = &mut self.state;
        s.layers.clear();
        s.layer_ms.clear();
        s.dwell_ms = 0.0;
        s.slide_ms = 0.0;
        s.paused = false;
        s.ended = false;
        s.since_end_ms = 0.0;
        s.media_done.clear();
        s.fired_once.clear();
        s.path_ms = 0.0;
        s.path_runs.clear();

        if s.nav_lock.forward || s.nav_lock.back {
            s.nav_lock = NavLock::default();
            fx.push(Effect::NavLockChanged { forward: false, back: false });
        }
        if matches!(slide.kind, SlideKind::Results { .. }) {
            s.reviewing = false;
        }
        // A review shows the answers as they were given.
        if revisit && !s.reviewing && effective_revisit(&slide) == SlideRevisit::Reset {
            // Blocks in a `resume` layer keep their states with the layer.
            let mut resumed: BTreeSet<Id> = BTreeSet::new();
            for layer in slide.base.layers.iter().filter(|l| l.revisit_behavior == LayerRevisit::Resume) {
                layer.blocks.iter().for_each(|b| b.walk(&mut |x| {
                    resumed.insert(x.id().clone());
                }));
            }
            for b in slide.all_blocks().into_iter().filter(|b| !resumed.contains(b.id())) {
                s.block_states.remove(b.id());
                s.classes.remove(b.id());
            }
            s.answers.remove(slide.id());
        }
        for v in self.course.variables.iter().filter(|v| v.scope == VariableScope::Slide) {
            if s.variables.set(&v.id, v.default_value.clone()) {
                fx.push(Effect::VariableChanged { variable_id: v.id.clone(), value: v.default_value.clone() });
            }
        }
        s.visited.insert(slide.id().clone());
        let mut started = Vec::new();
        for layer in &slide.base.layers {
            let visible = match (layer.revisit_behavior, s.layer_memory.get(&layer.id)) {
                (LayerRevisit::Resume, Some(&was_shown)) => was_shown,
                _ => layer.visible,
            };
            if visible {
                s.layers.push(layer.id.clone());
                started.push(layer.id.clone());
            }
        }
        fx.push(Effect::SlideEntered { slide_id: slide.id().clone(), revisit });
        self.refresh_score_variables();
        queue.push_back((TriggerEvent::SlideStart, depth));
        queue.extend(started.into_iter().map(|layer_id| (TriggerEvent::LayerStart { layer_id }, depth)));
    }

    // -----------------------------------------------------------------------
    // Timeline
    // -----------------------------------------------------------------------

    /// Length of the slide timeline in ms: the authored duration, else the
    /// slide's duration, else when the last animation or timed block ends;
    /// never shorter than the slide's voiceover.
    pub fn timeline_length(slide: &Slide) -> f64 {
        let voiceover = slide.base.audio.as_ref().and_then(|a| Some(a.start_ms + a.duration_ms?)).unwrap_or(0.0);
        Self::visual_length(slide).max(voiceover)
    }

    fn visual_length(slide: &Slide) -> f64 {
        let authored = slide.base.timeline.as_ref().map(|t| t.duration).unwrap_or(0.0);
        if authored > 0.0 {
            return authored;
        }
        if let Some(d) = slide.base.duration {
            return d;
        }
        content_length(slide.base.timeline.as_ref(), slide.base.blocks.iter())
    }

    /// Length of a layer's own timeline in ms: its authored duration, else
    /// when its last animation or timed block ends.
    pub fn layer_length(layer: &SlideLayer) -> f64 {
        let authored = layer.timeline.as_ref().map(|t| t.duration).filter(|d| *d > 0.0);
        authored.unwrap_or_else(|| content_length(layer.timeline.as_ref(), layer.blocks.iter()))
    }

    fn tick(&mut self, ms: f64, fx: &mut Vec<Effect>, queue: &mut Queue) {
        if !self.state.started {
            return;
        }
        self.state.total_ms += ms;
        self.state.dwell_ms += ms;
        let slide = self.current_slide().clone();
        self.tick_layers(&slide, ms, fx, queue);
        self.tick_paths(&slide, ms, queue);

        let base_paused = self.state.paused || self.layer_pauses_base(&slide);
        if !base_paused && !self.state.ended {
            self.advance_timeline(&slide, ms, fx, queue);
        } else if self.state.ended {
            self.state.since_end_ms += ms;
        }
        self.auto_advance(&slide, fx, queue);
    }

    /// Run the clock of triggered motion paths on by `ms` while one is
    /// moving, and queue `motionComplete` for each that has arrived.
    fn tick_paths(&mut self, slide: &Slide, ms: f64, queue: &mut Queue) {
        if self.state.path_runs.values().all(|r| r.done) {
            return;
        }
        self.state.path_ms += ms;
        let now = self.state.path_ms;
        let blocks = slide.all_blocks();
        let mut arrived = Vec::new();
        for (id, run) in self.state.path_runs.iter_mut().filter(|(_, r)| !r.done) {
            let duration = blocks.iter().flat_map(|b| &b.base.motion_paths).find(|m| &m.id == id).map_or(0.0, |m| m.duration);
            if now >= run.start_ms + duration {
                run.done = true;
                arrived.push(id.clone());
            }
        }
        queue.extend(arrived.into_iter().map(|path_id| (TriggerEvent::MotionComplete { path_id }, 0)));
    }

    /// How far a block has moved along its triggered motion paths.
    fn path_offset(&self, block: &Block) -> (f64, f64) {
        let latest = block
            .base
            .motion_paths
            .iter()
            .filter(|m| m.on_trigger)
            .filter_map(|m| self.state.path_runs.get(&m.id).filter(|r| self.state.path_ms >= r.start_ms).map(|r| (m, r)))
            .max_by(|a, b| a.1.start_ms.total_cmp(&b.1.start_ms));
        let Some((m, run)) = latest else { return (0.0, 0.0) };
        let raw = if m.duration <= 0.0 { 1.0 } else { (self.state.path_ms - run.start_ms) / m.duration };
        m.run_offset(&block.base.position, (run.base_x, run.base_y), raw)
    }

    /// Start a run of a motion path, from where its object is now.
    fn move_along(&mut self, path_id: &Id, fx: &mut Vec<Effect>) {
        let slide = self.current_slide();
        let found = slide.all_blocks().into_iter().find(|b| b.base.motion_paths.iter().any(|m| &m.id == path_id));
        let Some(block) = found else {
            fx.push(Effect::Refused { reason: Refusal::UnknownTarget });
            return;
        };
        let base = self.path_offset(block);
        let start_ms = self.state.path_ms;
        self.state.path_runs.insert(path_id.clone(), PathRun { start_ms, base_x: base.0, base_y: base.1, done: false });
    }

    /// Move the slide timeline on by `ms`: queue the cue points and timed
    /// triggers crossed, stop at a pausing cue, and loop or end at the
    /// timeline's length.
    fn advance_timeline(&mut self, slide: &Slide, ms: f64, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let from = self.state.slide_ms;
        let to = self.cross_cue_points(slide, from, from + ms, fx, queue);
        for t in slide.base.triggers.iter() {
            if let TriggerEvent::TimelineReach { cue_point_id: None, time: Some(at), layer_id: None } = &t.event {
                if *at > from && *at <= to {
                    queue.push_back((t.event.clone(), 0));
                }
            }
        }
        self.state.slide_ms = to;
        let length = Self::timeline_length(slide);
        if !self.state.paused && to >= length {
            let looping = slide.base.timeline.as_ref().is_some_and(|t| t.looping);
            if looping && length > 0.0 {
                self.state.slide_ms = 0.0;
            } else {
                self.state.slide_ms = length;
                self.state.ended = true;
                queue.push_back((TriggerEvent::TimelineEnd, 0));
            }
        }
    }

    /// Queue the cue points in `(from, to]` in time order. A pausing cue
    /// pauses the timeline there; returns where the timeline stops.
    fn cross_cue_points(&mut self, slide: &Slide, from: f64, to: f64, fx: &mut Vec<Effect>, queue: &mut Queue) -> f64 {
        let cues = slide.base.timeline.as_ref().map(|t| t.cue_points.as_slice()).unwrap_or(&[]);
        let mut crossed: Vec<_> = cues.iter().filter(|c| c.time > from && c.time <= to).collect();
        crossed.sort_by(|a, b| a.time.total_cmp(&b.time));
        for cue in crossed {
            queue.push_back((TriggerEvent::TimelineReach { cue_point_id: Some(cue.id.clone()), time: None, layer_id: None }, 0));
            if cue.pause_timeline || cue.wait_for_click {
                self.state.paused = true;
                fx.push(Effect::TimelinePaused);
                return cue.time;
            }
        }
        to
    }

    /// Go to the next slide once the timeline has ended and the slide's
    /// advance delay has passed, if the slide advances by itself. Triggers
    /// queued this tick run first, and win if they navigate.
    fn auto_advance(&mut self, slide: &Slide, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let auto = slide.base.advance_behavior == scormcraft_core::schema::AdvanceBehavior::Auto
            || slide.base.timeline.as_ref().is_some_and(|t| t.auto_advance);
        if self.state.lightbox.is_some() {
            return;
        }
        if !(auto && self.state.ended && self.state.since_end_ms >= slide.base.advance_delay_ms as f64) {
            return;
        }
        self.run_triggers(queue, fx);
        self.update_slide_completion();
        if let Some(next) = next_position(&self.route(), &self.outline, self.state.position) {
            if self.current_slide().id() == slide.id() {
                self.go(next, true, 0, fx, queue);
            }
        }
    }

    /// On leaving a slide, note whether each `resume` layer was shown, for
    /// when the learner returns.
    fn remember_layers(&mut self) {
        let layers: Vec<(Id, bool)> = self
            .current_slide()
            .base
            .layers
            .iter()
            .filter(|l| l.revisit_behavior == LayerRevisit::Resume)
            .map(|l| (l.id.clone(), self.state.layers.contains(&l.id)))
            .collect();
        self.state.layer_memory.extend(layers);
    }

    // -----------------------------------------------------------------------
    // Voiceover and subtitles
    // -----------------------------------------------------------------------

    /// The current slide's voiceover recording for `locale`, else for the
    /// course's language, else for any locale (the first by key).
    pub fn narration_src(&self, locale: &LocaleKey) -> Option<&MediaSrc> {
        let audio = self.current_slide().base.audio.as_ref()?;
        self.locale_fallback(&audio.src, locale).map(|(_, src)| src)
    }

    /// Whether the voiceover starts by itself when the slide does.
    pub fn narration_autoplay(&self) -> bool {
        self.current_slide().base.audio.as_ref().is_some_and(|a| a.autoplay)
    }

    /// Whether the slide clock is running, so the voiceover should be
    /// playing: not paused by the learner or a trigger, a layer, or the end.
    pub fn narration_running(&self) -> bool {
        let s = &self.state;
        s.started && !s.paused && !s.ended && !self.layer_pauses_base(self.current_slide()) && s.slide_ms >= self.narration_start_ms()
    }

    fn narration_start_ms(&self) -> f64 {
        self.current_slide().base.audio.as_ref().map_or(0.0, |a| a.start_ms)
    }

    /// How far into the voiceover the slide clock is.
    pub fn narration_ms(&self) -> f64 {
        (self.state.slide_ms - self.narration_start_ms()).max(0.0)
    }

    /// Whether the current slide has subtitles in some language.
    pub fn has_captions(&self) -> bool {
        self.current_slide().base.audio.as_ref().is_some_and(|a| a.captions.values().any(|c| !c.is_empty()))
    }

    /// Whether subtitles show: the learner's choice, else the course's
    /// `showCaptions` (on when the course sets no player config).
    pub fn captions_on(&self) -> bool {
        self.state.captions.unwrap_or_else(|| self.course.player.as_ref().map(|p| p.show_captions).unwrap_or(true))
    }

    /// The current slide's subtitles in `locale` (same fallbacks as
    /// [`Player::narration_src`]), in time order.
    pub fn captions(&self, locale: &LocaleKey) -> &[CaptionCue] {
        let Some(audio) = self.current_slide().base.audio.as_ref() else { return &[] };
        self.locale_fallback(&audio.captions, locale).map(|(_, cues)| cues.as_slice()).unwrap_or(&[])
    }

    /// Whether the learner could jump to `slide_id` now (the menu shows
    /// the ones they can't as locked).
    pub fn can_go_to(&self, slide_id: &Id) -> bool {
        self.learner_seek(slide_id).is_ok()
    }

    /// Length of the current slide's timeline, in ms.
    pub fn slide_length_ms(&self) -> f64 {
        Self::timeline_length(self.current_slide())
    }

    /// The subtitle at the slide clock, in `locale` with the same fallbacks
    /// as [`Player::narration_src`]. Shown or not, whatever the learner's
    /// choice; see [`Player::captions_on`].
    pub fn caption_now(&self, locale: &LocaleKey) -> Option<&CaptionCue> {
        let audio = self.current_slide().base.audio.as_ref()?;
        let (key, _) = self.locale_fallback(&audio.captions, locale)?;
        audio.caption_at(key, self.state.slide_ms - audio.start_ms)
    }

    /// The entry for `locale`, else for the course's language, else the
    /// first one.
    fn locale_fallback<'a, V>(&self, map: &'a BTreeMap<LocaleKey, V>, locale: &LocaleKey) -> Option<(&'a LocaleKey, &'a V)> {
        map.get_key_value(locale)
            .or_else(|| map.get_key_value(&self.course.metadata.language))
            .or_else(|| map.iter().next())
    }

    fn layer_pauses_base(&self, slide: &Slide) -> bool {
        slide.base.layers.iter().any(|l| l.pause_base_timeline && self.state.layers.contains(&l.id))
    }

    fn tick_layers(&mut self, slide: &Slide, ms: f64, fx: &mut Vec<Effect>, queue: &mut Queue) {
        for layer in &slide.base.layers {
            if !self.state.layers.contains(&layer.id) {
                continue;
            }
            let t = self.state.layer_ms.entry(layer.id.clone()).or_insert(0.0);
            let from = *t;
            *t += ms;
            let to = *t;
            // Timed triggers on the layer's own timeline.
            for trigger in &slide.base.triggers {
                if let TriggerEvent::TimelineReach { cue_point_id: None, time: Some(at), layer_id: Some(on) } = &trigger.event {
                    if on == &layer.id && *at > from && *at <= to {
                        queue.push_back((trigger.event.clone(), 0));
                    }
                }
            }
            let length = Self::layer_length(layer);
            if layer.hide_on_timeline_end && to >= length {
                self.hide_layer(&layer.id, fx);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Triggers
    // -----------------------------------------------------------------------

    fn run_triggers(&mut self, queue: &mut Queue, fx: &mut Vec<Effect>) {
        // Held through a shared handle: the slide is not copied for each event.
        let course = Arc::clone(&self.course);
        let mut index: Option<(usize, HashMap<&Id, &Block>)> = None;
        while let Some((event, depth)) = queue.pop_front() {
            if self.chain_stopped {
                queue.clear();
                return;
            }
            if depth >= MAX_CASCADE {
                continue;
            }
            let (si, li) = self.outline.slot(self.state.position);
            let slide = &course.scenes[si].slides[li];
            // Built the first time a trigger asks about an object's state, and
            // kept while the input stays on the same slide.
            if index.as_ref().is_some_and(|(at, _)| *at != self.state.position) {
                index = None;
            }
            'triggers: for trigger in slide
                .base
                .triggers
                .iter()
                .filter(|t| t.enabled && event_matches(&t.event, &event))
            {
                if trigger.once && self.state.fired_once.contains(&trigger.id) {
                    continue;
                }
                if !self.state.variables.all_hold(&trigger.conditions) {
                    continue;
                }
                if !trigger.state_conditions.is_empty() {
                    self.chain_conditions += trigger.state_conditions.len();
                    if self.chain_conditions > MAX_CHAIN_CONDITIONS {
                        self.chain_stopped = true;
                        queue.clear();
                        fx.push(Effect::TriggerLimit { slide_id: slide.id().clone() });
                        return;
                    }
                    if index.is_none() {
                        let all = slide.all_blocks();
                        // Building the index costs a lookup per block, so it
                        // counts against the same limit as the conditions.
                        self.chain_conditions += all.len();
                        if self.chain_conditions > MAX_CHAIN_CONDITIONS {
                            self.chain_stopped = true;
                            queue.clear();
                            fx.push(Effect::TriggerLimit { slide_id: slide.id().clone() });
                            return;
                        }
                        let mut m = HashMap::with_capacity(all.len());
                        for b in all {
                            m.entry(b.id()).or_insert(b);
                        }
                        index = Some((self.state.position, m));
                    }
                    let blocks = &index.as_ref().expect("index built above").1;
                    if !self.states_hold(&trigger.state_conditions, blocks) {
                        continue;
                    }
                }
                if trigger.once {
                    self.state.fired_once.insert(trigger.id.clone());
                }
                for action in &trigger.actions {
                    self.chain_actions += 1;
                    if self.chain_actions > MAX_CHAIN_ACTIONS {
                        self.chain_stopped = true;
                        queue.clear();
                        fx.push(Effect::TriggerLimit { slide_id: slide.id().clone() });
                        return;
                    }
                    if self.act(action, depth, fx, queue) {
                        // Navigated: the old slide's remaining work is moot,
                        // and `queue` now holds the new slide's SlideStart.
                        break 'triggers;
                    }
                }
            }
        }
    }

    /// Run one action. Returns true if it navigated.
    fn act(&mut self, action: &TriggerAction, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) -> bool {
        // Leaving for another slide from a lightbox leaves it for good: the
        // way on starts from the slide it was opened over.
        if matches!(
            action,
            TriggerAction::GoToSlide { .. }
                | TriggerAction::GoToScene { .. }
                | TriggerAction::NextSlide
                | TriggerAction::PrevSlide
                | TriggerAction::RestartCourse
                | TriggerAction::ReviewQuiz
        ) {
            self.close_lightbox(fx);
        }
        match action {
            TriggerAction::OpenLightbox { slide_id } => self.open_lightbox(slide_id, depth, fx, queue),
            TriggerAction::RestartCourse => {
                self.restart_course(depth, fx, queue);
                true
            }
            TriggerAction::GoToSlide { slide_id } => {
                let pos = self.outline.position(slide_id);
                self.go_or_refuse(pos, depth, fx, queue)
            }
            TriggerAction::ReviewQuiz => {
                let first = self.route().into_iter().find(|&p| {
                    let s = self.slide_at(p);
                    matches!(s.kind, SlideKind::Quiz { .. }) || s.base.freeform_interaction.is_some()
                });
                self.state.reviewing = first.is_some();
                self.go_or_refuse(first, depth, fx, queue)
            }
            TriggerAction::GoToScene { scene_id } => {
                let pos = self.course.scenes.iter().position(|s| &s.id == scene_id).and_then(|i| self.outline.scene_start(i));
                self.go_or_refuse(pos, depth, fx, queue)
            }
            TriggerAction::NextSlide => match next_position(&self.route(), &self.outline, self.state.position) {
                Some(pos) => self.go_or_refuse(Some(pos), depth, fx, queue),
                None => {
                    fx.push(Effect::Refused { reason: Refusal::AtEnd });
                    false
                }
            },
            TriggerAction::PrevSlide => match self.state.history.pop() {
                Some(pos) => {
                    self.go(pos, false, depth + 1, fx, queue);
                    true
                }
                None => {
                    fx.push(Effect::Refused { reason: Refusal::AtStart });
                    false
                }
            },
            _ => {
                self.act_in_place(action, depth, fx, queue);
                false
            }
        }
    }

    /// Run the triggers on the player's Next or Previous button. True if one
    /// of them navigated, which takes the place of the learner's own step.
    fn button_triggers(&mut self, event: TriggerEvent, fx: &mut Vec<Effect>, queue: &mut Queue) -> bool {
        let before = fx.len();
        queue.push_back((event, 0));
        self.run_triggers(queue, fx);
        fx[before..].iter().any(|e| matches!(e, Effect::SlideEntered { .. }))
    }

    /// Whether every one of `conditions` holds: each object is in (or, when
    /// negated, is not in) the state. An object not on the slide is in none.
    fn states_hold(&self, conditions: &[StateCondition], blocks: &HashMap<&Id, &Block>) -> bool {
        conditions.iter().all(|c| {
            let is = blocks.get(&c.target_id).is_some_and(|b| self.block_state(b) == c.state);
            is != c.negate
        })
    }

    /// Show `slide_id` over the current slide until the learner closes it.
    /// The slide is played as the current one, so its timeline, layers and
    /// triggers work; the one under it is kept to come back to.
    fn open_lightbox(&mut self, slide_id: &Id, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) -> bool {
        let pos = self.outline.position(slide_id).filter(|p| *p != self.state.position);
        let Some(pos) = pos.filter(|_| self.state.lightbox.is_none()) else {
            fx.push(Effect::Refused { reason: Refusal::UnknownTarget });
            return false;
        };
        let s = &self.state;
        let away = Suspended {
            position: s.position,
            layers: s.layers.clone(),
            layer_ms: s.layer_ms.clone(),
            dwell_ms: s.dwell_ms,
            slide_ms: s.slide_ms,
            paused: s.paused,
            ended: s.ended,
            since_end_ms: s.since_end_ms,
            media_done: s.media_done.clone(),
            fired_once: s.fired_once.clone(),
            path_ms: s.path_ms,
            path_runs: s.path_runs.clone(),
            nav_lock: s.nav_lock.clone(),
        };
        queue.clear();
        fx.push(Effect::SlideExited { slide_id: self.current_slide().id().clone() });
        self.state.lightbox = Some(away);
        self.enter(pos, depth + 1, fx, queue);
        true
    }

    /// Close the lightbox, if one is open, and go back to the slide under it
    /// as the learner left it.
    fn close_lightbox(&mut self, fx: &mut Vec<Effect>) {
        let Some(away) = self.state.lightbox.take() else { return };
        fx.push(Effect::SlideExited { slide_id: self.current_slide().id().clone() });
        self.remember_layers();
        let locked = self.state.nav_lock.clone();
        let s = &mut self.state;
        s.position = if away.position < self.outline.len() {
            away.position
        } else {
            0
        };
        s.layers = away.layers;
        s.layer_ms = away.layer_ms;
        s.dwell_ms = away.dwell_ms;
        s.slide_ms = away.slide_ms;
        s.paused = away.paused;
        s.ended = away.ended;
        s.since_end_ms = away.since_end_ms;
        s.media_done = away.media_done;
        s.fired_once = away.fired_once;
        s.path_ms = away.path_ms;
        s.path_runs = away.path_runs;
        s.nav_lock = away.nav_lock;
        if s.nav_lock != locked {
            fx.push(Effect::NavLockChanged { forward: s.nav_lock.forward, back: s.nav_lock.back });
        }
        fx.push(Effect::SlideEntered { slide_id: self.current_slide().id().clone(), revisit: true });
    }

    /// Start over at the first slide with variables, object states and
    /// layers as they began. Answers and what has been completed stand.
    fn restart_course(&mut self, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) {
        self.state.variables = Variables::new(&self.course.variables);
        self.state.block_states.clear();
        self.state.classes.clear();
        self.state.layer_memory.clear();
        self.state.history.clear();
        let first = self.route().first().copied().unwrap_or(0);
        self.go(first, false, depth + 1, fx, queue);
    }

    /// Trigger navigation to `pos`, or an `UnknownTarget` refusal if there is
    /// none. Returns true if it navigated.
    fn go_or_refuse(&mut self, pos: Option<usize>, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) -> bool {
        match pos {
            Some(p) => {
                self.go(p, true, depth + 1, fx, queue);
                true
            }
            None => {
                fx.push(Effect::Refused { reason: Refusal::UnknownTarget });
                false
            }
        }
    }

    /// An action that stays on the slide. Most emit an effect only when they
    /// change something; media, URL, audio and feedback actions always do.
    fn act_in_place(&mut self, action: &TriggerAction, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) {
        match action {
            TriggerAction::GoToSlide { .. }
            | TriggerAction::GoToScene { .. }
            | TriggerAction::NextSlide
            | TriggerAction::PrevSlide
            | TriggerAction::OpenLightbox { .. }
            | TriggerAction::RestartCourse
            | TriggerAction::ReviewQuiz => unreachable!("navigating actions are handled by act"),
            TriggerAction::ShowLayer { layer_id } => self.show_layer(layer_id, depth, fx, queue),
            TriggerAction::HideLayer { layer_id } => self.hide_layer(layer_id, fx),
            TriggerAction::ToggleLayer { layer_id } => {
                if self.state.layers.contains(layer_id) {
                    self.hide_layer(layer_id, fx)
                } else {
                    self.show_layer(layer_id, depth, fx, queue)
                }
            }
            TriggerAction::SetVariable { variable_id, value, operator } => {
                if self.state.variables.apply(variable_id, *operator, value) {
                    let v = self.state.variables.get(variable_id).cloned().expect("just set");
                    fx.push(Effect::VariableChanged { variable_id: variable_id.clone(), value: v });
                    queue.push_back((TriggerEvent::VariableChange { variable_id: variable_id.clone() }, depth + 1));
                }
            }
            TriggerAction::SubmitResults => {
                if !self.slide_questions().is_empty() {
                    fx.push(Effect::SubmitAnswers);
                } else {
                    self.submit_picks(fx, queue);
                }
                self.update_slide_completion();
                self.update_status(fx);
            }
            TriggerAction::ExitCourse => fx.push(Effect::ExitCourse),
            TriggerAction::PlayMedia { object_id } => fx.push(Effect::PlayMedia { block_id: object_id.clone() }),
            TriggerAction::PauseMedia { object_id } => fx.push(Effect::PauseMedia { block_id: object_id.clone() }),
            TriggerAction::StopMedia { object_id } => fx.push(Effect::StopMedia { block_id: object_id.clone() }),
            TriggerAction::PauseTimeline => self.set_paused(true, fx),
            TriggerAction::ResumeTimeline => self.set_paused(false, fx),
            TriggerAction::RestartTimeline => self.restart_timeline(fx),
            TriggerAction::OpenUrl { url, target } => {
                fx.push(Effect::OpenUrl { url: url.clone(), new_tab: *target == LinkTarget::Blank })
            }
            TriggerAction::PlayAudio { src } => fx.push(Effect::PlayAudio { src: src.clone() }),
            TriggerAction::ShowFeedback { message, style } => {
                fx.push(Effect::Feedback { message: message.clone(), style: *style })
            }
            TriggerAction::AddClass { target_id, class_name } => {
                if self.state.classes.entry(target_id.clone()).or_default().insert(class_name.clone()) {
                    fx.push(Effect::AddClass { block_id: target_id.clone(), class_name: class_name.clone() });
                }
            }
            TriggerAction::MoveAlongPath { path_id } => self.move_along(path_id, fx),
            TriggerAction::SetState { target_id, state } => {
                if self.state.block_states.get(target_id) != Some(state) {
                    self.state.block_states.insert(target_id.clone(), state.clone());
                    fx.push(Effect::BlockState { block_id: target_id.clone(), state: state.clone() });
                    queue.push_back((TriggerEvent::StateChange { target_id: target_id.clone(), state: Some(state.clone()) }, depth + 1));
                }
            }
            TriggerAction::LockNavigation { direction } => self.set_lock(*direction, true, fx),
            TriggerAction::UnlockNavigation { direction } => self.set_lock(*direction, false, fx),
        }
    }

    /// Whether the timeline is stopped at a cue that waits for a click.
    pub fn waiting_for_click(&self) -> bool {
        let at = self.state.slide_ms;
        let cues = self.current_slide().base.timeline.as_ref().map(|t| t.cue_points.as_slice()).unwrap_or(&[]);
        self.state.paused && cues.iter().any(|c| c.wait_for_click && c.time == at)
    }

    /// Use a press of Next on the slide's next click step, if it has one:
    /// start the step being waited for, or else finish what is playing and
    /// wait at the following step. False once every step has been shown.
    fn click_step(&mut self, fx: &mut Vec<Effect>) -> bool {
        if self.state.lightbox.is_some() {
            return false;
        }
        if self.waiting_for_click() {
            self.set_paused(false, fx);
            return true;
        }
        let at = self.state.slide_ms;
        let cues = self.current_slide().base.timeline.as_ref().map(|t| t.cue_points.as_slice()).unwrap_or(&[]);
        let next = cues.iter().filter(|c| c.wait_for_click && c.time > at).map(|c| c.time).min_by(f64::total_cmp);
        let Some(time) = next else { return false };
        self.state.slide_ms = time;
        self.set_paused(true, fx);
        true
    }

    fn set_paused(&mut self, paused: bool, fx: &mut Vec<Effect>) {
        if self.state.paused != paused {
            self.state.paused = paused;
            fx.push(if paused { Effect::TimelinePaused } else { Effect::TimelineResumed });
        }
    }

    /// Jump the timeline to `ms`, within the slide. Cue points and timed
    /// triggers between are not fired; the learner chose to skip them.
    fn seek(&mut self, ms: f64) {
        let length = Self::timeline_length(self.current_slide());
        self.state.slide_ms = if ms.is_finite() { ms.clamp(0.0, length) } else { 0.0 };
        self.state.ended = false;
        self.state.since_end_ms = 0.0;
    }

    fn restart_timeline(&mut self, fx: &mut Vec<Effect>) {
        self.state.slide_ms = 0.0;
        self.state.ended = false;
        self.state.paused = false;
        self.state.since_end_ms = 0.0;
        self.state.path_ms = 0.0;
        self.state.path_runs.clear();
        fx.push(Effect::TimelineRestarted);
    }

    fn set_lock(&mut self, dir: NavDirection, on: bool, fx: &mut Vec<Effect>) {
        let before = self.state.nav_lock.clone();
        if matches!(dir, NavDirection::Next | NavDirection::Both) {
            self.state.nav_lock.forward = on;
        }
        if matches!(dir, NavDirection::Prev | NavDirection::Both) {
            self.state.nav_lock.back = on;
        }
        if self.state.nav_lock != before {
            let NavLock { forward, back } = self.state.nav_lock;
            fx.push(Effect::NavLockChanged { forward, back });
        }
    }

    /// Whether the layer hides the others when shown, or `None` when the
    /// slide has no such layer. Nothing of the layer is copied.
    fn layer_hides_others(&self, id: &Id) -> Option<bool> {
        self.current_slide().base.layers.iter().find(|l| &l.id == id).map(|l| l.hide_other_layers)
    }

    fn show_layer(&mut self, id: &Id, depth: usize, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let Some(hides_others) = self.layer_hides_others(id) else {
            fx.push(Effect::Refused { reason: Refusal::UnknownTarget });
            return;
        };
        if hides_others {
            for other in self.state.layers.clone() {
                if &other != id {
                    self.hide_layer(&other, fx);
                }
            }
        }
        if !self.state.layers.contains(id) {
            self.state.layers.push(id.clone());
            self.state.layer_ms.insert(id.clone(), 0.0);
            fx.push(Effect::LayerShown { layer_id: id.clone() });
            queue.push_back((TriggerEvent::LayerStart { layer_id: id.clone() }, depth + 1));
        }
    }

    fn hide_layer(&mut self, id: &Id, fx: &mut Vec<Effect>) {
        if let Some(i) = self.state.layers.iter().position(|l| l == id) {
            self.state.layers.remove(i);
            self.state.layer_ms.remove(id);
            fx.push(Effect::LayerHidden { layer_id: id.clone() });
        }
    }

    // -----------------------------------------------------------------------
    // Answers and scoring
    // -----------------------------------------------------------------------

    fn max_attempts(&self, q: Option<&Question>) -> Option<u32> {
        let n = q.and_then(|q| q.base.max_attempts).unwrap_or(self.course.scoring.max_attempts);
        (n > 0).then_some(n)
    }

    /// Where a question sends a learner whose last answer was wrong: its
    /// remediation slide. `None` until then, or when it has none.
    pub fn remediation(&self, question_id: &Id) -> Option<&Id> {
        let record = self.state.answers.get(question_id)?;
        let q = self.course.slides().flat_map(|s| self.questions_on(s)).find(|q| &q.base.id == question_id)?;
        let target = &q.base.remediation.as_ref()?.slide_id;
        (!record.grade.correct && self.outline.position(target).is_some()).then_some(target)
    }

    /// The slide's pick-one or pick-many question when it still waits for a
    /// Submit button: its answer key and the objects now picked. `None` once
    /// answered, or when a trigger submits it on picking.
    pub fn pick_to_submit(&self) -> Option<(Id, Vec<Id>)> {
        let slide = self.current_slide();
        let choices = match &slide.base.freeform_interaction {
            Some(FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices }) => choices,
            _ => return None,
        };
        let submits_itself = slide.base.triggers.iter().any(|t| {
            t.enabled && matches!(t.event, TriggerEvent::StateChange { .. }) && t.actions.contains(&TriggerAction::SubmitResults)
        });
        if submits_itself || self.state.answers.contains_key(slide.id()) {
            return None;
        }
        Some((slide.id().clone(), self.picked(choices)))
    }

    fn picked(&self, choices: &[BlockChoice]) -> Vec<Id> {
        choices.iter().map(|c| c.block_id.clone()).filter(|id| self.state.block_states.get(id).is_some_and(|s| s == "selected")).collect()
    }

    /// Grade the slide's pick-one or pick-many question from the objects
    /// now selected. Once per attempt at the course: a trigger on the result
    /// that submits again changes nothing.
    fn submit_picks(&mut self, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let slide = self.current_slide();
        let choices = match &slide.base.freeform_interaction {
            Some(FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices }) => choices,
            _ => return,
        };
        if self.state.answers.contains_key(slide.id()) {
            return;
        }
        let picked = self.picked(choices);
        if !picked.is_empty() {
            let id = slide.id().clone();
            self.submit(id, Answer::Choices(picked), fx, queue);
        }
    }

    fn submit(&mut self, id: Id, answer: Answer, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let slide = self.current_slide().clone();
        let question = self.questions_on(&slide).into_iter().find(|q| q.base.id == id).cloned();
        let result = match (&question, &slide.base.freeform_interaction) {
            (Some(q), _) => grade_question(q, &answer),
            (None, Some(f)) if slide.id() == &id => grade_freeform(f, &answer),
            _ => {
                fx.push(Effect::Refused { reason: Refusal::UnknownTarget });
                return;
            }
        };
        let limit = self.max_attempts(question.as_ref());
        let attempts = self.state.answers.get(&id).map(|r| r.attempts).unwrap_or(0);
        if limit.is_some_and(|l| attempts >= l) {
            fx.push(Effect::Refused { reason: Refusal::NoAttemptsLeft });
            return;
        }
        let grade = match result {
            Ok(g) => g,
            Err(e) => {
                fx.push(Effect::AnswerRejected { id, incomplete: e == GradeError::Incomplete });
                return;
            }
        };
        let attempts = attempts + 1;
        self.state.answers.insert(id.clone(), AnswerRecord { attempts, grade: grade.clone() });
        let attempts_left = limit.map(|l| l - attempts);
        let correct = grade.correct;
        fx.push(Effect::Graded { id: id.clone(), grade, attempts, attempts_left });
        let question_id = question.map(|q| q.base.id);
        queue.push_back((
            if correct { TriggerEvent::QuizPass { question_id } } else { TriggerEvent::QuizFail { question_id } },
            0,
        ));
    }

    /// Every assessable item on the route: (answer key, points possible).
    fn assessable(&self) -> Vec<(Id, f64)> {
        let mut out = Vec::new();
        for pos in self.route() {
            let slide = self.slide_at(pos);
            for q in self.questions_on(slide) {
                out.push((q.base.id.clone(), q.base.points));
            }
            if slide.base.freeform_interaction.is_some() {
                out.push((slide.id().clone(), crate::grade::FREEFORM_POINTS));
            }
        }
        out
    }

    /// Whether the learner has answered anything that is scored.
    pub fn has_scored_answers(&self) -> bool {
        self.assessable().iter().any(|(k, _)| self.state.answers.contains_key(k))
    }

    /// What text shows for `%Name%`: every variable's value by its name, and
    /// the score under the names Storyline courses use (`Results.ScorePoints`,
    /// `Quiz1.ScorePercent`: any prefix, as `*.ScorePoints`).
    pub fn text_values(&self) -> BTreeMap<String, String> {
        fn shown(n: f64) -> String {
            if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", n as i64) } else { format!("{:.2}", n).trim_end_matches('0').trim_end_matches('.').to_owned() }
        }
        let mut out = BTreeMap::new();
        for v in &self.course.variables {
            let value = match self.state.variables.get(&v.id) {
                Some(ScalarValue::Number(n)) => shown(*n),
                Some(ScalarValue::String(s)) => s.clone(),
                Some(ScalarValue::Bool(b)) => b.to_string(),
                None => continue,
            };
            out.insert(v.name.clone(), value);
        }
        let items = self.assessable();
        let possible: f64 = items.iter().map(|(_, p)| p).sum();
        let earned: f64 = items.iter().filter_map(|(k, _)| self.state.answers.get(k)).map(|r| r.grade.earned).fold(0.0, |a, b| a + b);
        let pass = self.course.scoring.passing_score;
        let percent = if possible > 0.0 { (earned / possible * 100.0).clamp(0.0, 100.0) } else { 0.0 };
        for (k, v) in [
            ("ScorePoints", earned),
            ("ScorePercent", percent.round()),
            ("MaxPoints", possible),
            ("PassPercent", pass),
            ("PassPoints", (pass / 100.0 * possible).ceil()),
        ] {
            out.insert(format!("*.{k}"), shown(v));
        }
        out
    }

    /// Variables named as Storyline names a quiz's (`Results.ScorePoints`,
    /// `Quiz1.PassPercent`) hold the current figures, so conditions can
    /// compare them.
    fn refresh_score_variables(&mut self) {
        let figures = self.text_values();
        let fresh: Vec<(Id, f64)> = self
            .course
            .variables
            .iter()
            .filter_map(|v| {
                let (quiz, name) = v.name.split_once('.')?;
                if quiz != "Results" && !quiz.starts_with("Quiz") {
                    return None;
                }
                Some((v.id.clone(), figures.get(&format!("*.{name}"))?.parse().ok()?))
            })
            .collect();
        for (id, value) in fresh {
            self.state.variables.set(&id, ScalarValue::Number(value));
        }
    }

    /// Score as a percentage, if the route assesses anything.
    pub fn score(&self) -> Option<f64> {
        let items = self.assessable();
        let possible: f64 = items.iter().map(|(_, p)| p).sum();
        if possible <= 0.0 {
            return None;
        }
        // A float sum of nothing is -0.0, which an LMS reads as "-0".
        let earned = items.iter().filter_map(|(k, _)| self.state.answers.get(k)).map(|r| r.grade.earned).fold(0.0, |a, b| a + b);
        Some((earned / possible * 100.0).clamp(0.0, 100.0))
    }

    fn retry(&mut self, fx: &mut Vec<Effect>, queue: &mut Queue) {
        let slide = self.current_slide();
        let SlideKind::Results { retry_allowed, max_retries, .. } = &slide.kind else {
            fx.push(Effect::Refused { reason: Refusal::RetryNotAllowed });
            return;
        };
        if !retry_allowed || self.state.retries >= *max_retries {
            fx.push(Effect::Refused { reason: Refusal::RetryNotAllowed });
            return;
        }
        self.state.retries += 1;
        self.state.reviewing = false;
        let assessed: BTreeSet<Id> = self.assessable().into_iter().map(|(k, _)| k).collect();
        self.state.answers.retain(|k, _| !assessed.contains(k));
        self.draw_pools();
        let first = self.route().into_iter().find(|&p| {
            let s = self.slide_at(p);
            matches!(s.kind, SlideKind::Quiz { .. } | SlideKind::QuizPool { .. }) || s.base.freeform_interaction.is_some()
        });
        if let Some(pos) = first {
            self.go(pos, true, 0, fx, queue);
        }
    }

    /// xorshift64* (Vigna 2016). Draws are reproducible from `rng`, so
    /// changing the generator changes which questions a seed draws.
    fn next_random(&mut self) -> u64 {
        let mut x = self.state.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn draw_pools(&mut self) {
        let course = self.course.clone();
        for slide in course.slides() {
            let SlideKind::QuizPool { pool_id } = &slide.kind else { continue };
            let Some(pool) = course.question_pools.iter().find(|p| &p.id == pool_id) else { continue };
            let mut ids: Vec<Id> = pool.questions.iter().map(|q| q.base.id.clone()).collect();
            for i in (1..ids.len()).rev() {
                let j = (self.next_random() % (i as u64 + 1)) as usize;
                ids.swap(i, j);
            }
            ids.truncate(pool.draw_count as usize);
            self.state.draws.insert(slide.id().clone(), ids);
        }
    }

    // -----------------------------------------------------------------------
    // Completion
    // -----------------------------------------------------------------------

    /// Whether a slide's completion rule is met. Only meaningful for the
    /// current slide for time and media rules.
    pub fn slide_complete(&self, slide: &Slide) -> bool {
        let answered = |k: &Id| self.state.answers.contains_key(k);
        let keys: Vec<Id> = self
            .questions_on(slide)
            .iter()
            .map(|q| q.base.id.clone())
            .chain(slide.base.freeform_interaction.as_ref().map(|_| slide.id().clone()))
            .collect();
        match &slide.base.completion_rule {
            None | Some(SlideCompletionRule::Visited) => self.state.visited.contains(slide.id()),
            Some(SlideCompletionRule::Duration { minimum_ms }) => {
                self.state.completed_slides.contains(slide.id())
                    || (self.current_slide().id() == slide.id() && self.state.dwell_ms >= *minimum_ms as f64)
            }
            Some(SlideCompletionRule::MediaComplete { object_id }) => {
                self.state.completed_slides.contains(slide.id()) || self.state.media_done.contains(object_id)
            }
            Some(SlideCompletionRule::InteractionAttempted) => keys.iter().any(answered),
            Some(SlideCompletionRule::AllInteractions) => keys.iter().all(answered),
            Some(SlideCompletionRule::ScoreAtLeast { minimum }) => {
                let (earned, possible) = keys
                    .iter()
                    .filter_map(|k| self.state.answers.get(k))
                    .fold((0.0, 0.0), |(e, p), r| (e + r.grade.earned, p + r.grade.possible));
                possible > 0.0 && earned / possible * 100.0 >= *minimum
            }
            Some(SlideCompletionRule::VariableEquals { variable_id, value }) => {
                self.state.variables.get(variable_id) == Some(value)
            }
        }
    }

    fn update_slide_completion(&mut self) {
        if !self.state.started {
            return;
        }
        let slide = self.current_slide();
        if self.slide_complete(slide) {
            let id = slide.id().clone();
            self.state.completed_slides.insert(id);
        }
    }

    fn course_rule_holds(&self, rule: &CourseCompletionRule, route: &[usize]) -> bool {
        let visited = route.iter().filter(|&&p| self.state.visited.contains(self.slide_at(p).id())).count();
        match rule {
            CourseCompletionRule::AllSlides => {
                !route.is_empty() && route.iter().all(|&p| self.state.completed_slides.contains(self.slide_at(p).id()))
            }
            CourseCompletionRule::ScoreAtLeast { minimum } => self.score().is_some_and(|s| s >= *minimum),
            CourseCompletionRule::SlidesVisited { minimum } => visited >= *minimum as usize,
            CourseCompletionRule::PercentViewed { minimum } => {
                !route.is_empty() && visited as f64 / route.len() as f64 * 100.0 >= *minimum
            }
            CourseCompletionRule::Custom { variable_id, operator, value } => self
                .state
                .variables
                .get(variable_id)
                .is_some_and(|v| crate::vars::compare(v, *operator, value)),
        }
    }

    fn update_status(&mut self, fx: &mut Vec<Effect>) {
        if !self.state.started {
            return;
        }
        let default = CompletionConfig::default();
        let config = self.course.completion.as_ref().unwrap_or(&default);
        let route = self.route();
        let holds = |r: &CourseCompletionRule| self.course_rule_holds(r, &route);
        // No rules means nothing can complete the course; `all` over an empty
        // list would otherwise complete it the moment it starts.
        let completed = self.state.completed
            || (!config.course_rules.is_empty()
                && match config.logic_operator {
                    RuleCombinator::All => config.course_rules.iter().all(holds),
                    RuleCombinator::Any => config.course_rules.iter().any(holds),
                });
        let score = self.score();
        let passed = match (self.course.scoring.mode, score) {
            (ScoringMode::Graded, Some(s)) if completed => Some(s >= self.course.scoring.passing_score),
            _ => None,
        };
        if completed != self.state.completed || passed != self.state.passed {
            self.state.completed = completed;
            self.state.passed = passed;
            fx.push(Effect::Status { completed, passed, score });
        }
    }
}

fn effective_revisit(slide: &Slide) -> SlideRevisit {
    match slide.base.revisit_behavior {
        SlideRevisit::Auto => match slide.kind {
            SlideKind::Content => SlideRevisit::Reset,
            _ => SlideRevisit::Resume,
        },
        other => other,
    }
}

/// When the last animation or timed block finishes, in ms.
fn content_length<'a>(timeline: Option<&Timeline>, blocks: impl Iterator<Item = &'a Block>) -> f64 {
    let anim = timeline.map(|t| t.entries.iter().map(|e| e.start_time + e.total_duration()).fold(0.0, f64::max)).unwrap_or(0.0);
    let timed = blocks
        .map(|b| {
            let appears = b.base.start_sec.unwrap_or(0.0) * 1000.0;
            let window = match (b.base.start_sec, b.base.duration_sec) {
                (Some(s), Some(d)) => (s + d) * 1000.0,
                (Some(s), None) => s * 1000.0,
                _ => 0.0,
            };
            // Motion paths start when the block appears unless they say.
            let paths = b.base.motion_paths.iter().filter(|m| !m.on_trigger).map(|m| m.start_time.unwrap_or(appears) + m.duration).fold(0.0, f64::max);
            window.max(paths)
        })
        .fold(0.0, f64::max);
    anim.max(timed)
}

fn event_matches(authored: &TriggerEvent, happened: &TriggerEvent) -> bool {
    use TriggerEvent::*;
    match (authored, happened) {
        (TimelineReach { cue_point_id: Some(a), .. }, TimelineReach { cue_point_id: Some(b), .. }) => a == b,
        (TimelineReach { cue_point_id: None, time: Some(a), layer_id: la }, TimelineReach { cue_point_id: None, time: Some(b), layer_id: lb }) => a == b && la == lb,
        (TimelineReach { .. }, _) | (_, TimelineReach { .. }) => false,
        (StateChange { target_id: a, state: wanted }, StateChange { target_id: b, state }) => a == b && (wanted.is_none() || wanted == state),
        (KeyPress { key: a }, KeyPress { key: b }) => a.eq_ignore_ascii_case(b),
        (QuizPass { question_id: None }, QuizPass { .. }) | (QuizFail { question_id: None }, QuizFail { .. }) => true,
        (a, b) => a == b,
    }
}

