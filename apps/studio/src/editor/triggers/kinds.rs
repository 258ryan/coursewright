//! The kinds of action and event the editor offers, grouped the way the
//! pickers list them, and a sensible starting value for each. Every kind
//! the player runs is here, so the editor offers exactly what plays.

use scormcraft_core::schema::{
    FeedbackStyle, LinkTarget, LocalizedString, NavDirection, ScalarValue, SetOperator, SwipeDirection, TriggerAction,
    TriggerEvent, VariableType,
};
use scormcraft_core::{Id, MediaSrc};

use super::lookup::Lookup;
use crate::i18n::mark;

/// Stand-in for an audio file that hasn't been chosen yet. The editor
/// refuses to save a trigger that still has it.
pub const NO_AUDIO: &str = "audio/choose-a-file.mp3";

/// A reference that points at nothing yet, so the editor shows it as
/// unresolved until the author picks a target.
fn unset() -> Id {
    Id::new()
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    GoToSlide,
    GoToScene,
    NextSlide,
    PrevSlide,
    LockNavigation,
    UnlockNavigation,
    ShowLayer,
    HideLayer,
    ToggleLayer,
    PlayMedia,
    PauseMedia,
    StopMedia,
    PlayAudio,
    PauseTimeline,
    ResumeTimeline,
    RestartTimeline,
    SetVariable,
    SubmitResults,
    OpenUrl,
    ShowFeedback,
    AddClass,
    SetState,
    ExitCourse,
    MoveAlongPath,
    OpenLightbox,
    RestartCourse,
    ReviewQuiz,
}

use ActionKind as A;

/// The action picker's groups, in order.
pub const ACTION_GROUPS: [(&str, &[ActionKind]); 7] = [
    (mark("Navigation"), &[A::NextSlide, A::PrevSlide, A::GoToSlide, A::GoToScene, A::OpenLightbox, A::LockNavigation, A::UnlockNavigation, A::RestartCourse, A::ReviewQuiz, A::ExitCourse]),
    (mark("Layers"), &[A::ShowLayer, A::HideLayer, A::ToggleLayer]),
    (mark("Media"), &[A::PlayMedia, A::PauseMedia, A::StopMedia, A::PlayAudio]),
    (mark("Timeline"), &[A::PauseTimeline, A::ResumeTimeline, A::RestartTimeline]),
    (mark("Variables"), &[A::SetVariable]),
    (mark("Quiz"), &[A::SubmitResults]),
    (mark("Other"), &[A::ShowFeedback, A::OpenUrl, A::SetState, A::AddClass, A::MoveAlongPath]),
];

impl ActionKind {
    /// A stable key for `<option value>`, and its label.
    pub fn info(self) -> (&'static str, &'static str) {
        match self {
            A::GoToSlide => ("go-to-slide", mark("Jump to slide")),
            A::GoToScene => ("go-to-scene", mark("Jump to scene")),
            A::NextSlide => ("next-slide", mark("Go to next slide")),
            A::PrevSlide => ("prev-slide", mark("Go to previous slide")),
            A::LockNavigation => ("lock-navigation", mark("Lock navigation")),
            A::UnlockNavigation => ("unlock-navigation", mark("Unlock navigation")),
            A::ShowLayer => ("show-layer", mark("Show layer")),
            A::HideLayer => ("hide-layer", mark("Hide layer")),
            A::ToggleLayer => ("toggle-layer", mark("Toggle layer")),
            A::PlayMedia => ("play-media", mark("Play media")),
            A::PauseMedia => ("pause-media", mark("Pause media")),
            A::StopMedia => ("stop-media", mark("Stop media")),
            A::PlayAudio => ("play-audio", mark("Play a sound")),
            A::PauseTimeline => ("pause-timeline", mark("Pause timeline")),
            A::ResumeTimeline => ("resume-timeline", mark("Resume timeline")),
            A::RestartTimeline => ("restart-timeline", mark("Restart timeline")),
            A::SetVariable => ("set-variable", mark("Adjust variable")),
            A::SubmitResults => ("submit-results", mark("Submit results")),
            A::OpenUrl => ("open-url", mark("Open a web page")),
            A::ShowFeedback => ("show-feedback", mark("Show a message")),
            A::AddClass => ("add-class", mark("Add a style class")),
            A::SetState => ("set-state", mark("Change object state")),
            A::ExitCourse => ("exit-course", mark("Exit course")),
            A::MoveAlongPath => ("move-along-path", mark("Move an object along its path")),
            A::OpenLightbox => ("open-lightbox", mark("Show a slide in a lightbox")),
            A::RestartCourse => ("restart-course", mark("Restart the course")),
            A::ReviewQuiz => ("review-quiz", mark("Review the quiz")),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        ACTION_GROUPS.iter().flat_map(|(_, ks)| ks.iter()).copied().find(|k| k.info().0 == key)
    }

    pub fn of(action: &TriggerAction) -> Self {
        match action {
            TriggerAction::GoToSlide { .. } => A::GoToSlide,
            TriggerAction::GoToScene { .. } => A::GoToScene,
            TriggerAction::NextSlide => A::NextSlide,
            TriggerAction::PrevSlide => A::PrevSlide,
            TriggerAction::LockNavigation { .. } => A::LockNavigation,
            TriggerAction::UnlockNavigation { .. } => A::UnlockNavigation,
            TriggerAction::ShowLayer { .. } => A::ShowLayer,
            TriggerAction::HideLayer { .. } => A::HideLayer,
            TriggerAction::ToggleLayer { .. } => A::ToggleLayer,
            TriggerAction::PlayMedia { .. } => A::PlayMedia,
            TriggerAction::PauseMedia { .. } => A::PauseMedia,
            TriggerAction::StopMedia { .. } => A::StopMedia,
            TriggerAction::PlayAudio { .. } => A::PlayAudio,
            TriggerAction::PauseTimeline => A::PauseTimeline,
            TriggerAction::ResumeTimeline => A::ResumeTimeline,
            TriggerAction::RestartTimeline => A::RestartTimeline,
            TriggerAction::SetVariable { .. } => A::SetVariable,
            TriggerAction::SubmitResults => A::SubmitResults,
            TriggerAction::OpenUrl { .. } => A::OpenUrl,
            TriggerAction::ShowFeedback { .. } => A::ShowFeedback,
            TriggerAction::AddClass { .. } => A::AddClass,
            TriggerAction::SetState { .. } => A::SetState,
            TriggerAction::ExitCourse => A::ExitCourse,
            TriggerAction::MoveAlongPath { .. } => A::MoveAlongPath,
            TriggerAction::OpenLightbox { .. } => A::OpenLightbox,
            TriggerAction::RestartCourse => A::RestartCourse,
            TriggerAction::ReviewQuiz => A::ReviewQuiz,
        }
    }

    /// A new action of this kind, aimed at something that exists where
    /// possible. `selected` is the block picked on the canvas, if any.
    pub fn starting(self, l: &Lookup, selected: Option<&Id>) -> TriggerAction {
        let slide_id = || {
            let current = l.slide.id();
            l.course.slides().map(|s| s.id()).find(|id| *id != current).unwrap_or(current).clone()
        };
        let layer_id = || l.slide.base.layers.first().map(|x| x.id.clone()).unwrap_or_else(unset);
        let media_id = || {
            let media = l.slide.all_blocks().into_iter().find(|b| matches!(b.kind.type_name(), "video" | "audio"));
            media.map(|b| b.id().clone()).or_else(|| selected.cloned()).unwrap_or_else(unset)
        };
        let block_id = || selected.cloned().or_else(|| l.slide.all_blocks().first().map(|b| b.id().clone())).unwrap_or_else(unset);
        match self {
            A::GoToSlide => TriggerAction::GoToSlide { slide_id: slide_id() },
            A::GoToScene => TriggerAction::GoToScene { scene_id: l.course.scenes.first().map(|s| s.id.clone()).unwrap_or_else(unset) },
            A::NextSlide => TriggerAction::NextSlide,
            A::PrevSlide => TriggerAction::PrevSlide,
            A::LockNavigation => TriggerAction::LockNavigation { direction: NavDirection::Next },
            A::UnlockNavigation => TriggerAction::UnlockNavigation { direction: NavDirection::Next },
            A::ShowLayer => TriggerAction::ShowLayer { layer_id: layer_id() },
            A::HideLayer => TriggerAction::HideLayer { layer_id: layer_id() },
            A::ToggleLayer => TriggerAction::ToggleLayer { layer_id: layer_id() },
            A::PlayMedia => TriggerAction::PlayMedia { object_id: media_id() },
            A::PauseMedia => TriggerAction::PauseMedia { object_id: media_id() },
            A::StopMedia => TriggerAction::StopMedia { object_id: media_id() },
            A::PlayAudio => TriggerAction::PlayAudio { src: MediaSrc::try_from(NO_AUDIO).expect("placeholder is a valid path") },
            A::PauseTimeline => TriggerAction::PauseTimeline,
            A::ResumeTimeline => TriggerAction::ResumeTimeline,
            A::RestartTimeline => TriggerAction::RestartTimeline,
            A::SetVariable => match l.course.variables.iter().find(|v| !v.system) {
                Some(v) => TriggerAction::SetVariable {
                    variable_id: v.id.clone(),
                    value: set_value_for(v.kind, SetOperator::Set, &v.default_value),
                    operator: SetOperator::Set,
                },
                None => TriggerAction::SetVariable { variable_id: unset(), value: ScalarValue::Number(1.0), operator: SetOperator::Set },
            },
            A::SubmitResults => TriggerAction::SubmitResults,
            A::ExitCourse => TriggerAction::ExitCourse,
            A::OpenUrl => TriggerAction::OpenUrl { url: "https://".into(), target: LinkTarget::Blank },
            A::ShowFeedback => TriggerAction::ShowFeedback {
                message: LocalizedString::single(l.course.metadata.language.as_str(), ""),
                style: FeedbackStyle::Info,
            },
            A::AddClass => TriggerAction::AddClass { target_id: block_id(), class_name: "highlight".into() },
            A::SetState => TriggerAction::SetState { target_id: block_id(), state: "hover".into() },
            A::MoveAlongPath => TriggerAction::MoveAlongPath { path_id: l.paths().first().map(|(id, _)| id.clone()).unwrap_or_else(unset) },
            A::OpenLightbox => TriggerAction::OpenLightbox { slide_id: slide_id() },
            A::RestartCourse => TriggerAction::RestartCourse,
            A::ReviewQuiz => TriggerAction::ReviewQuiz,
        }
    }
}

/// A value of the right type for a variable and operator: the variable's
/// own default for Set, a 1 for arithmetic, and none that matters for Toggle.
pub fn set_value_for(kind: VariableType, op: SetOperator, current: &ScalarValue) -> ScalarValue {
    match (kind, op) {
        (VariableType::Number, SetOperator::Set) => match current {
            ScalarValue::Number(n) => ScalarValue::Number(*n),
            _ => ScalarValue::Number(0.0),
        },
        (VariableType::Number, _) => ScalarValue::Number(1.0),
        (VariableType::Boolean, _) => ScalarValue::Bool(!matches!(current, ScalarValue::Bool(false))),
        (VariableType::String, _) => ScalarValue::String(match current {
            ScalarValue::String(s) => s.clone(),
            _ => String::new(),
        }),
    }
}

/// The set operators that do something for a variable of this type; the
/// player ignores the others.
pub fn operators_for(kind: VariableType) -> &'static [SetOperator] {
    match kind {
        VariableType::Number => &[SetOperator::Set, SetOperator::Add, SetOperator::Subtract, SetOperator::Multiply, SetOperator::Divide],
        VariableType::Boolean => &[SetOperator::Set, SetOperator::Toggle],
        VariableType::String => &[SetOperator::Set, SetOperator::Add],
    }
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Click,
    Hover,
    SlideStart,
    SlideEnd,
    TimelineEnd,
    TimelineReach,
    VariableChange,
    MediaComplete,
    MotionComplete,
    StateChange,
    LayerStart,
    NextButton,
    PrevButton,
    DragDrop,
    KeyPress,
    Swipe,
    QuizPass,
    QuizFail,
}

use EventKind as E;

/// The "When" picker's groups, in order.
pub const EVENT_GROUPS: [(&str, &[EventKind]); 7] = [
    (mark("Objects"), &[E::Click, E::Hover, E::StateChange, E::MediaComplete, E::MotionComplete, E::DragDrop]),
    (mark("Slide"), &[E::SlideStart, E::SlideEnd, E::NextButton, E::PrevButton]),
    (mark("Layers"), &[E::LayerStart]),
    (mark("Timeline"), &[E::TimelineEnd, E::TimelineReach]),
    (mark("Variables"), &[E::VariableChange]),
    (mark("Keyboard and touch"), &[E::KeyPress, E::Swipe]),
    (mark("Quiz"), &[E::QuizPass, E::QuizFail]),
];

impl EventKind {
    pub fn info(self) -> (&'static str, &'static str) {
        match self {
            E::Click => ("click", mark("The user clicks an object")),
            E::Hover => ("hover", mark("The user hovers over an object")),
            E::SlideStart => ("slide-start", mark("The slide starts")),
            E::SlideEnd => ("slide-end", mark("The slide ends")),
            E::TimelineEnd => ("timeline-end", mark("The timeline ends")),
            E::TimelineReach => ("timeline-reach", mark("The timeline reaches a time or cue point")),
            E::VariableChange => ("variable-change", mark("A variable changes")),
            E::MediaComplete => ("media-complete", mark("Audio or video finishes playing")),
            E::MotionComplete => ("motion-complete", mark("An object finishes moving along its path")),
            E::StateChange => ("state-change", mark("An object changes state")),
            E::LayerStart => ("layer-start", mark("A layer is shown")),
            E::NextButton => ("next-button", mark("The user presses the Next button")),
            E::PrevButton => ("prev-button", mark("The user presses the Previous button")),
            E::DragDrop => ("drag-drop", mark("An object is dropped on another")),
            E::KeyPress => ("key-press", mark("The user presses a key")),
            E::Swipe => ("swipe", mark("The user swipes")),
            E::QuizPass => ("quiz-pass", mark("The learner answers correctly")),
            E::QuizFail => ("quiz-fail", mark("The learner answers incorrectly")),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        EVENT_GROUPS.iter().flat_map(|(_, ks)| ks.iter()).copied().find(|k| k.info().0 == key)
    }

    pub fn of(event: &TriggerEvent) -> Self {
        match event {
            TriggerEvent::Click { .. } => E::Click,
            TriggerEvent::Hover { .. } => E::Hover,
            TriggerEvent::SlideStart => E::SlideStart,
            TriggerEvent::SlideEnd => E::SlideEnd,
            TriggerEvent::TimelineEnd => E::TimelineEnd,
            TriggerEvent::TimelineReach { .. } => E::TimelineReach,
            TriggerEvent::VariableChange { .. } => E::VariableChange,
            TriggerEvent::MediaComplete { .. } => E::MediaComplete,
            TriggerEvent::MotionComplete { .. } => E::MotionComplete,
            TriggerEvent::StateChange { .. } => E::StateChange,
            TriggerEvent::LayerStart { .. } => E::LayerStart,
            TriggerEvent::NextButton => E::NextButton,
            TriggerEvent::PrevButton => E::PrevButton,
            TriggerEvent::DragDrop { .. } => E::DragDrop,
            TriggerEvent::KeyPress { .. } => E::KeyPress,
            TriggerEvent::Swipe { .. } => E::Swipe,
            TriggerEvent::QuizPass { .. } => E::QuizPass,
            TriggerEvent::QuizFail { .. } => E::QuizFail,
        }
    }

    /// A new event of this kind, aimed at the selected block where that
    /// fits, else the first block on the slide.
    pub fn starting(self, l: &Lookup, selected: Option<&Id>) -> TriggerEvent {
        let blocks = l.slide.all_blocks();
        let first = || selected.cloned().or_else(|| blocks.first().map(|b| b.id().clone())).unwrap_or_else(unset);
        match self {
            E::Click => TriggerEvent::Click { target_id: first() },
            E::Hover => TriggerEvent::Hover { target_id: first() },
            E::SlideStart => TriggerEvent::SlideStart,
            E::SlideEnd => TriggerEvent::SlideEnd,
            E::TimelineEnd => TriggerEvent::TimelineEnd,
            E::TimelineReach => match cue_points(l).first() {
                Some((id, _)) => TriggerEvent::TimelineReach { cue_point_id: Some(id.clone()), time: None, layer_id: None },
                None => TriggerEvent::TimelineReach { cue_point_id: None, time: Some(1000.0), layer_id: None },
            },
            E::VariableChange => {
                TriggerEvent::VariableChange { variable_id: l.course.variables.first().map(|v| v.id.clone()).unwrap_or_else(unset) }
            }
            E::MediaComplete => {
                let media = blocks.iter().find(|b| matches!(b.kind.type_name(), "video" | "audio"));
                TriggerEvent::MediaComplete { object_id: media.map(|b| b.id().clone()).unwrap_or_else(first) }
            }
            E::MotionComplete => TriggerEvent::MotionComplete { path_id: l.paths().first().map(|(id, _)| id.clone()).unwrap_or_else(unset) },
            E::StateChange => TriggerEvent::StateChange { target_id: first(), state: None },
            E::LayerStart => TriggerEvent::LayerStart { layer_id: l.slide.base.layers.first().map(|x| x.id.clone()).unwrap_or_else(unset) },
            E::NextButton => TriggerEvent::NextButton,
            E::PrevButton => TriggerEvent::PrevButton,
            E::DragDrop => {
                let source = first();
                let target = blocks.iter().map(|b| b.id()).find(|id| **id != source).cloned().unwrap_or_else(unset);
                TriggerEvent::DragDrop { source_id: source, target_id: target }
            }
            E::KeyPress => TriggerEvent::KeyPress { key: "Enter".into() },
            E::Swipe => TriggerEvent::Swipe { direction: SwipeDirection::Left },
            E::QuizPass => TriggerEvent::QuizPass { question_id: None },
            E::QuizFail => TriggerEvent::QuizFail { question_id: None },
        }
    }
}

/// Cue points on the slide's own timeline and its layers', with labels.
pub fn cue_points(l: &Lookup) -> Vec<(Id, String)> {
    let own = l.slide.base.timeline.iter();
    let layers = l.slide.base.layers.iter().filter_map(|x| x.timeline.as_ref());
    own.chain(layers).flat_map(|t| &t.cue_points).filter_map(|c| l.cue_label(&c.id).map(|label| (c.id.clone(), label))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::triggers::lookup::fixture::{course, id};

    #[test]
    fn every_kind_has_a_unique_key_that_round_trips() {
        let actions: Vec<_> = ACTION_GROUPS.iter().flat_map(|(_, k)| k.iter().copied()).collect();
        assert_eq!(actions.len(), 27);
        for k in &actions {
            assert_eq!(ActionKind::from_key(k.info().0), Some(*k));
        }
        let events: Vec<_> = EVENT_GROUPS.iter().flat_map(|(_, k)| k.iter().copied()).collect();
        assert_eq!(events.len(), 18);
        for k in &events {
            assert_eq!(EventKind::from_key(k.info().0), Some(*k));
        }
    }

    #[test]
    fn starting_values_are_of_their_own_kind_and_aimed_at_real_things() {
        let c = course();
        let slide = c.find_slide(&id(3)).unwrap();
        let l = Lookup::new(&c, slide);
        let groups = ACTION_GROUPS.iter().flat_map(|(_, k)| k.iter().copied());
        for k in groups {
            assert_eq!(ActionKind::of(&k.starting(&l, None)), k);
        }
        for k in EVENT_GROUPS.iter().flat_map(|(_, k)| k.iter().copied()) {
            assert_eq!(EventKind::of(&k.starting(&l, None)), k);
        }
        assert_eq!(ActionKind::GoToSlide.starting(&l, None), TriggerAction::GoToSlide { slide_id: id(7) });
        assert_eq!(ActionKind::ShowLayer.starting(&l, None), TriggerAction::ShowLayer { layer_id: id(5) });
        assert_eq!(EventKind::Click.starting(&l, Some(&id(9))), TriggerEvent::Click { target_id: id(9) });
        assert_eq!(EventKind::Click.starting(&l, None), TriggerEvent::Click { target_id: id(4) });
    }

    #[test]
    fn operators_match_what_the_player_applies() {
        assert!(operators_for(VariableType::Number).contains(&SetOperator::Multiply));
        assert!(!operators_for(VariableType::Boolean).contains(&SetOperator::Add));
        assert_eq!(operators_for(VariableType::String), &[SetOperator::Set, SetOperator::Add]);
        assert_eq!(set_value_for(VariableType::Number, SetOperator::Add, &ScalarValue::Number(0.0)), ScalarValue::Number(1.0));
    }
}
