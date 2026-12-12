//! Logic that runs around blocks: questions, variables, timeline, triggers,
//! completion rules, branching, screen recordings, TTS and freeform
//! interactions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::blocks::is_safe_action_target;
use super::primitives::{d, ComparisonOperator, Easing, LocalizedString, Position, ScalarValue, Size};
use super::styling::TextStyle;
use crate::limits::*;
use crate::types::{CaptionSrc, Color, Id, LocaleKey, MediaSrc};
use crate::validate::{Validate, Validator};

// ---------------------------------------------------------------------------
// Questions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AnswerChoice {
    pub id: Id,
    pub text: LocalizedString,
    #[serde(default)]
    pub correct: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<LocalizedString>,
}

impl Validate for AnswerChoice {
    fn validate(&self, v: &mut Validator) {
        v.nested("text", &self.text);
        v.nested("feedback", &self.feedback);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MatchPair {
    pub id: Id,
    pub prompt: LocalizedString,
    #[serde(rename = "match")]
    pub matches: LocalizedString,
    /// Shown when the learner mismatches this pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<LocalizedString>,
}

impl Validate for MatchPair {
    fn validate(&self, v: &mut Validator) {
        v.nested("prompt", &self.prompt);
        v.nested("match", &self.matches);
        v.nested("feedback", &self.feedback);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AcceptedAnswer {
    /// Never empty: an empty accepted answer would match an empty response.
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<LocalizedString>,
}

impl Validate for AcceptedAnswer {
    fn validate(&self, v: &mut Validator) {
        v.len_between("value", &self.value, 1, MAX_NAME);
        v.nested("feedback", &self.feedback);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DragItem {
    pub id: Id,
    pub label: LocalizedString,
    pub zone: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DropZone {
    pub id: String,
    pub label: LocalizedString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<LocalizedString>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct QuestionFeedback {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correct: Option<LocalizedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incorrect: Option<LocalizedString>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Remediation {
    pub slide_id: Id,
}

fn ten() -> f64 {
    10.0
}

/// Fields shared by every question type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QuestionBase {
    pub id: Id,
    pub prompt: LocalizedString,
    /// At most 10,000 so SCORM 1.2 scores don't overflow.
    #[serde(default = "ten")]
    pub points: f64,
    /// Overrides the course attempt limit; 0 = unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    /// Points for a wrong answer on all-or-nothing types; negative = penalty.
    #[serde(default)]
    pub incorrect_points: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<QuestionFeedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<Remediation>,
    /// Asked on the slide itself rather than in the player's quiz panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Box<QuestionPlacement>>,
}

/// A question laid out on its slide, the way Storyline draws one: the
/// slide's own blocks show the prompt and the Submit button (a button whose
/// action is `submit`), and each choice sits in a box of its own. Only
/// multiple-choice questions can be placed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QuestionPlacement {
    /// One box per choice, in the order of the choices.
    pub choices: Vec<PlacedBox>,
    /// How the choices' words look; the theme's body text when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<TextStyle>,
    /// The colour of a picked choice's mark; the theme's accent when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<Color>,
}

/// A box on the slide, in stage pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlacedBox {
    pub position: Position,
    pub size: Size,
}

impl Validate for PlacedBox {
    fn validate(&self, v: &mut Validator) {
        v.nested("size", &self.size);
    }
}

impl Validate for QuestionBase {
    fn validate(&self, v: &mut Validator) {
        v.nested("prompt", &self.prompt);
        v.range("points", self.points, 0.0, 10_000.0);
        if let Some(m) = self.max_attempts {
            v.range("maxAttempts", m.into(), 0.0, 1000.0);
        }
        v.range("incorrectPoints", self.incorrect_points, -10_000.0, 10_000.0);
        if let Some(f) = &self.feedback {
            v.nested("feedback/correct", &f.correct);
            v.nested("feedback/incorrect", &f.incorrect);
        }
        if let Some(p) = &self.placement {
            v.at("placement", |v| {
                v.each("choices", &p.choices, 50);
                if let Some(s) = &p.style {
                    v.nested("style", s);
                }
            });
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum QuestionKind {
    MultipleChoice {
        choices: Vec<AnswerChoice>,
        #[serde(default, rename = "allowMultiple")]
        allow_multiple: bool,
    },
    TrueFalse {
        #[serde(rename = "correctAnswer")]
        correct_answer: bool,
    },
    Matching {
        pairs: Vec<MatchPair>,
    },
    FillInBlank {
        #[serde(rename = "acceptedAnswers")]
        accepted_answers: Vec<AcceptedAnswer>,
        #[serde(default, rename = "caseSensitive")]
        case_sensitive: bool,
    },
    DragDrop {
        items: Vec<DragItem>,
        zones: Vec<DropZone>,
    },
    /// A number from `min` to `max`, both allowed; equal for one exact answer.
    Numeric {
        min: f64,
        max: f64,
    },
    /// Items to put in order. They are listed here in the right one; the
    /// player shows them mixed up.
    Sequence {
        items: Vec<SequenceItem>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SequenceItem {
    pub id: Id,
    pub label: LocalizedString,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Question {
    #[serde(flatten)]
    pub base: QuestionBase,
    #[serde(flatten)]
    pub kind: QuestionKind,
}

impl Validate for Question {
    fn validate(&self, v: &mut Validator) {
        self.base.validate(v);
        match &self.kind {
            QuestionKind::MultipleChoice { choices, .. } => {
                v.count("choices", choices.len(), 2, 50);
                v.each("choices", choices, 50);
                if !choices.iter().any(|c| c.correct) {
                    v.error("choices", "at least one choice must be correct");
                }
                if self.base.placement.as_ref().is_some_and(|p| p.choices.len() != choices.len()) {
                    v.error("placement/choices", "must have one box per choice");
                }
            }
            QuestionKind::TrueFalse { .. } => {}
            QuestionKind::Matching { pairs } => {
                v.count("pairs", pairs.len(), 2, 50);
                v.each("pairs", pairs, 50);
            }
            QuestionKind::FillInBlank { accepted_answers, .. } => {
                v.count("acceptedAnswers", accepted_answers.len(), 1, 50);
                v.each("acceptedAnswers", accepted_answers, 50);
            }
            QuestionKind::DragDrop { items, zones } => validate_drag_drop(v, items, zones),
            QuestionKind::Numeric { min, max } => {
                if !(min.is_finite() && max.is_finite() && min <= max) {
                    v.error("max", "must be a number no smaller than min");
                }
            }
            QuestionKind::Sequence { items } => v.count("items", items.len(), 2, 50),
        }
        if self.base.placement.is_some() && !matches!(self.kind, QuestionKind::MultipleChoice { .. }) {
            v.error("placement", "only multiple-choice questions can be placed on the slide");
        }
    }
}

/// Items name their zone by its author-chosen id, so each item is checked
/// against the zone list.
fn validate_drag_drop(v: &mut Validator, items: &[DragItem], zones: &[DropZone]) {
    v.count("items", items.len(), 1, 50);
    v.count("zones", zones.len(), 1, 20);
    v.at("items", |v| {
        for (i, item) in items.iter().enumerate() {
            v.at(i, |v| {
                v.nested("label", &item.label);
                v.max_len("zone", &item.zone, MAX_NAME);
                if !zones.iter().any(|z| z.id == item.zone) {
                    v.error("zone", format!("no drop zone with id \"{}\"", item.zone));
                }
            });
        }
    });
    v.at("zones", |v| {
        for (i, z) in zones.iter().enumerate() {
            v.nested(&i.to_string(), z);
        }
    });
}

impl Validate for DropZone {
    fn validate(&self, v: &mut Validator) {
        v.max_len("id", &self.id, MAX_NAME);
        v.nested("label", &self.label);
        v.nested("feedback", &self.feedback);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QuestionPool {
    pub id: Id,
    pub name: String,
    pub questions: Vec<Question>,
    /// How many questions to draw per attempt.
    pub draw_count: u32,
}

impl Validate for QuestionPool {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.count("questions", self.questions.len(), 1, MAX_ITEMS);
        v.each("questions", &self.questions, MAX_ITEMS);
        let n = self.draw_count as usize;
        if n == 0 || n > self.questions.len() {
            v.error("drawCount", format!("must be 1..={} (the pool size)", self.questions.len()));
        }
    }
}

// ---------------------------------------------------------------------------
// Variables
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum VariableType {
    String,
    Number,
    Boolean,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum VariableScope {
    #[default]
    Course,
    Slide,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub id: Id,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: VariableType,
    pub default_value: ScalarValue,
    #[serde(default)]
    pub scope: VariableScope,
    /// Managed by the runtime (score, attempts, ...).
    #[serde(default)]
    pub system: bool,
}

impl Validate for Variable {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.nested("defaultValue", &self.default_value);
        let matches = matches!(
            (self.kind, &self.default_value),
            (VariableType::String, ScalarValue::String(_))
                | (VariableType::Number, ScalarValue::Number(_))
                | (VariableType::Boolean, ScalarValue::Bool(_))
        );
        if !matches {
            v.error("defaultValue", "does not match the variable type");
        }
    }
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum AnimationType {
    None,
    #[default]
    FadeIn,
    FadeOut,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    ZoomIn,
    ZoomOut,
    BounceIn,
    BounceOut,
    Pulse,
    Shake,
    Spin,
    Flip,
    Typewriter,
    Wipe,
    WipeOut,
    RandomBarsIn,
    RandomBarsOut,
    Blur,
    Grow,
    Shrink,
    Float,
    // Exits: the block flies off the slide to the left, right, top or bottom.
    SlideOutLeft,
    SlideOutRight,
    SlideOutUp,
    SlideOutDown,
    // Turns and grows in from nothing.
    SpinIn,
    // Turns and shrinks away to nothing.
    SpinOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum CssValue {
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PropertyTween {
    pub from: CssValue,
    pub to: CssValue,
}

fn ease() -> Easing {
    Easing::Ease
}

fn once() -> u32 {
    1
}

fn is_once(n: &u32) -> bool {
    *n == 1
}

/// The point of a block that an effect scales and turns around.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Origin {
    pub const ALL: [Origin; 9] = [
        Origin::TopLeft,
        Origin::Top,
        Origin::TopRight,
        Origin::Left,
        Origin::Center,
        Origin::Right,
        Origin::BottomLeft,
        Origin::Bottom,
        Origin::BottomRight,
    ];

    /// The CSS `transform-origin` value.
    pub fn css(self) -> &'static str {
        match self {
            Origin::TopLeft => "0% 0%",
            Origin::Top => "50% 0%",
            Origin::TopRight => "100% 0%",
            Origin::Left => "0% 50%",
            Origin::Center => "50% 50%",
            Origin::Right => "100% 50%",
            Origin::BottomLeft => "0% 100%",
            Origin::Bottom => "50% 100%",
            Origin::BottomRight => "100% 100%",
        }
    }
}

/// Most times an effect may repeat.
pub const MAX_REPEAT: u32 = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    /// Block this entry animates.
    pub object_id: Id,
    /// Milliseconds from slide start.
    pub start_time: f64,
    /// Milliseconds.
    pub duration: f64,
    #[serde(default)]
    pub animation: AnimationType,
    #[serde(default = "ease")]
    pub easing: Easing,
    /// Custom CSS properties to tween.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<BTreeMap<String, PropertyTween>>,
    /// Times the effect plays back to back; `duration` is one play.
    #[serde(default = "once", skip_serializing_if = "is_once")]
    pub repeat: u32,
    /// Play every second repeat backwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alternate: bool,
    /// The point the effect scales and turns around; the centre if unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

impl TimelineEntry {
    /// A single play of `animation` with the default easing.
    pub fn new(object_id: Id, animation: AnimationType, start_time: f64, duration: f64) -> Self {
        Self {
            object_id,
            start_time,
            duration,
            animation,
            easing: Easing::Ease,
            properties: None,
            repeat: 1,
            alternate: false,
            origin: None,
        }
    }

    /// Milliseconds from the first play's start to the last play's end.
    pub fn total_duration(&self) -> f64 {
        self.duration * f64::from(self.repeat.max(1))
    }
}

const MAX_TIMELINE_MS: f64 = 86_400_000.0;

impl Validate for TimelineEntry {
    fn validate(&self, v: &mut Validator) {
        v.range("startTime", self.start_time, 0.0, MAX_TIMELINE_MS);
        v.range("duration", self.duration, 0.0, MAX_TIMELINE_MS);
        v.range("repeat", f64::from(self.repeat), 1.0, f64::from(MAX_REPEAT));
        if let Some(p) = &self.properties {
            v.count("properties", p.len(), 0, 50);
            for (k, t) in p {
                v.max_len("properties", k, 100);
                for val in [&t.from, &t.to] {
                    if let CssValue::Text(s) = val {
                        v.max_len(&format!("properties/{k}"), s, MAX_NAME);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CuePoint {
    pub id: Id,
    /// Milliseconds from slide start.
    pub time: f64,
    /// Pause until the learner resumes.
    #[serde(default)]
    pub pause_timeline: bool,
    /// Wait here until the learner clicks the slide or presses Next, like a
    /// PowerPoint "on click" animation step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_for_click: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Validate for CuePoint {
    fn validate(&self, v: &mut Validator) {
        v.range("time", self.time, 0.0, MAX_TIMELINE_MS);
        v.opt_max_len("label", &self.label, MAX_NAME);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct Timeline {
    /// Milliseconds; 0 = no fixed length.
    pub duration: f64,
    pub entries: Vec<TimelineEntry>,
    pub cue_points: Vec<CuePoint>,
    pub auto_advance: bool,
    #[serde(rename = "loop")]
    pub looping: bool,
}

impl Validate for Timeline {
    fn validate(&self, v: &mut Validator) {
        v.range("duration", self.duration, 0.0, MAX_TIMELINE_MS);
        v.each("entries", &self.entries, MAX_ITEMS * 4);
        v.each("cuePoints", &self.cue_points, MAX_ITEMS);
    }
}

// ---------------------------------------------------------------------------
// Triggers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SwipeDirection {
    Left,
    Right,
    Up,
    Down,
}

/// What fires a trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TriggerEvent {
    Click { target_id: Id },
    Hover { target_id: Id },
    SlideStart,
    SlideEnd,
    TimelineEnd,
    /// Fires at a cue point or at `time` milliseconds. With `layerId`, the
    /// time is on that layer's own timeline, which starts when the layer is
    /// shown.
    TimelineReach {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cue_point_id: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer_id: Option<Id>,
    },
    /// A layer has just been shown (its timeline starts).
    LayerStart { layer_id: Id },
    /// A block has changed to a state (to any state, when `state` is not
    /// given): by a trigger, by a click (visited, selected) or by the
    /// pointer (hover, down).
    StateChange {
        target_id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<String>,
    },
    /// The learner pressed the player's Next button. Triggers that navigate
    /// take the place of the usual step to the next slide; any other
    /// trigger runs and then the learner goes on to the next slide.
    NextButton,
    /// The learner pressed the player's Previous button; see `nextButton`.
    PrevButton,
    VariableChange { variable_id: Id },
    MediaComplete { object_id: Id },
    /// A motion path has finished moving its object (see
    /// [`TriggerAction::MoveAlongPath`]).
    MotionComplete { path_id: Id },
    DragDrop { source_id: Id, target_id: Id },
    KeyPress { key: String },
    Swipe { direction: SwipeDirection },
    QuizPass {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_id: Option<Id>,
    },
    QuizFail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_id: Option<Id>,
    },
}

impl Validate for TriggerEvent {
    fn validate(&self, v: &mut Validator) {
        match self {
            TriggerEvent::StateChange { state: Some(state), .. } => v.len_between("state", state, 1, MAX_NAME),
            TriggerEvent::TimelineReach { cue_point_id, time, .. } => {
                v.opt_range("time", *time, 0.0, MAX_TIMELINE_MS);
                if cue_point_id.is_none() && time.is_none() {
                    v.error("", "timelineReach needs a cuePointId or a time");
                }
            }
            TriggerEvent::KeyPress { key } => v.len_between("key", key, 1, 50),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SetOperator {
    #[default]
    Set,
    Add,
    Subtract,
    Multiply,
    /// Dividing by zero leaves the variable as it was.
    Divide,
    Toggle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum LinkTarget {
    #[default]
    #[serde(rename = "_blank")]
    Blank,
    #[serde(rename = "_self")]
    Current,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum FeedbackStyle {
    Success,
    Error,
    #[default]
    Info,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum NavDirection {
    #[default]
    Next,
    Prev,
    Both,
}

/// What a trigger does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TriggerAction {
    GoToSlide { slide_id: Id },
    GoToScene { scene_id: Id },
    NextSlide,
    PrevSlide,
    ShowLayer { layer_id: Id },
    HideLayer { layer_id: Id },
    ToggleLayer { layer_id: Id },
    SetVariable {
        variable_id: Id,
        value: ScalarValue,
        #[serde(default)]
        operator: SetOperator,
    },
    SubmitResults,
    PlayMedia { object_id: Id },
    PauseMedia { object_id: Id },
    /// Stop video or audio and go back to its start.
    StopMedia { object_id: Id },
    PauseTimeline,
    ResumeTimeline,
    RestartTimeline,
    OpenUrl {
        url: String,
        #[serde(default)]
        target: LinkTarget,
    },
    PlayAudio { src: MediaSrc },
    ShowFeedback {
        message: LocalizedString,
        #[serde(default)]
        style: FeedbackStyle,
    },
    AddClass { target_id: Id, class_name: String },
    /// Switch a block to a built-in or block-defined state.
    SetState { target_id: Id, state: String },
    LockNavigation {
        #[serde(default)]
        direction: NavDirection,
    },
    UnlockNavigation {
        #[serde(default)]
        direction: NavDirection,
    },
    /// End the learner's session: report to the LMS one last time and close
    /// the course's window, where the browser allows it.
    ExitCourse,
    /// Move an object along one of its motion paths (`MotionPath.id`). The
    /// path's `relative` setting decides whether it starts from where the
    /// object is now. When it finishes, `motionComplete` fires.
    MoveAlongPath { path_id: Id },
    /// Show another slide in an overlay with a close button. The learner
    /// closes it and is back on the slide they were on, as they left it.
    OpenLightbox { slide_id: Id },
    /// Start the course over: variables, object states and answers go back
    /// to how they began, and the first slide plays. What has been reported
    /// to the LMS (completion, pass or fail) stands.
    RestartCourse,
    /// Go back to the first question with the answers still showing.
    ReviewQuiz,
}

static CLASS_RX: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^[A-Za-z_][A-Za-z0-9_-]*$").unwrap());

impl Validate for TriggerAction {
    fn validate(&self, v: &mut Validator) {
        match self {
            TriggerAction::SetVariable { value, .. } => v.nested("value", value),
            TriggerAction::OpenUrl { url, .. } => {
                v.max_len("url", url, MAX_URL);
                if !is_safe_action_target(true, url) {
                    v.error("url", "must be an https:// URL or relative path");
                }
            }
            TriggerAction::ShowFeedback { message, .. } => v.nested("message", message),
            TriggerAction::AddClass { class_name, .. } => {
                v.max_len("className", class_name, MAX_NAME);
                if !CLASS_RX.is_match(class_name) {
                    v.error("className", "must be a single CSS class name");
                }
            }
            TriggerAction::SetState { state, .. } => v.len_between("state", state, 1, MAX_NAME),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LogicOperator {
    And,
    Or,
}

/// `variable <operator> value`. Conditions fold left to right: each one's
/// `logicOperator` joins it to the result so far (default `and`); the first
/// condition's operator is ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub variable_id: Id,
    pub operator: ComparisonOperator,
    pub value: ScalarValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logic_operator: Option<LogicOperator>,
    /// Compare with this variable's current value instead of `value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_variable_id: Option<Id>,
}

impl Validate for Condition {
    fn validate(&self, v: &mut Validator) {
        v.nested("value", &self.value);
    }
}

/// "Object is in this state" (or, with `negate`, "is not"). All of a
/// trigger's state conditions must hold, as well as its variable conditions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StateCondition {
    pub target_id: Id,
    pub state: String,
    #[serde(default)]
    pub negate: bool,
}

impl Validate for StateCondition {
    fn validate(&self, v: &mut Validator) {
        v.len_between("state", &self.state, 1, MAX_NAME);
    }
}

/// When `event` happens and `conditions` hold, run `actions` in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Trigger {
    pub id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub event: TriggerEvent,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    /// Object states that must hold too.
    #[serde(default, rename = "stateConditions", skip_serializing_if = "Vec::is_empty")]
    pub state_conditions: Vec<StateCondition>,
    pub actions: Vec<TriggerAction>,
    /// Fire at most once per slide visit.
    #[serde(default)]
    pub once: bool,
    #[serde(default = "d::t")]
    pub enabled: bool,
}

impl Validate for Trigger {
    fn validate(&self, v: &mut Validator) {
        if let Some(n) = &self.name {
            v.len_between("name", n, 1, MAX_NAME);
        }
        v.nested("event", &self.event);
        v.each("conditions", &self.conditions, 20);
        v.each("stateConditions", &self.state_conditions, 20);
        v.count("actions", self.actions.len(), 1, 50);
        v.each("actions", &self.actions, 50);
    }
}

// ---------------------------------------------------------------------------
// Completion and branching
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SlideCompletionRule {
    Visited,
    Duration { minimum_ms: u64 },
    MediaComplete { object_id: Id },
    InteractionAttempted,
    ScoreAtLeast { minimum: f64 },
    AllInteractions,
    VariableEquals { variable_id: Id, value: ScalarValue },
}

impl Validate for SlideCompletionRule {
    fn validate(&self, v: &mut Validator) {
        match self {
            SlideCompletionRule::Duration { minimum_ms } => {
                v.range("minimumMs", *minimum_ms as f64, 0.0, 3_600_000.0)
            }
            SlideCompletionRule::ScoreAtLeast { minimum } => v.range("minimum", *minimum, 0.0, 100.0),
            SlideCompletionRule::VariableEquals { value, .. } => v.nested("value", value),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CourseCompletionRule {
    AllSlides,
    ScoreAtLeast { minimum: f64 },
    SlidesVisited { minimum: u32 },
    PercentViewed { minimum: f64 },
    Custom { variable_id: Id, operator: ComparisonOperator, value: ScalarValue },
}

impl Validate for CourseCompletionRule {
    fn validate(&self, v: &mut Validator) {
        match self {
            CourseCompletionRule::ScoreAtLeast { minimum } | CourseCompletionRule::PercentViewed { minimum } => {
                v.range("minimum", *minimum, 0.0, 100.0)
            }
            CourseCompletionRule::SlidesVisited { minimum } => {
                v.range("minimum", (*minimum).into(), 1.0, MAX_ITEMS as f64)
            }
            CourseCompletionRule::Custom { value, .. } => v.nested("value", value),
            CourseCompletionRule::AllSlides => {}
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RuleCombinator {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct CompletionConfig {
    pub course_rules: Vec<CourseCompletionRule>,
    pub logic_operator: RuleCombinator,
}

impl Default for CompletionConfig {
    fn default() -> Self {
        Self { course_rules: vec![CourseCompletionRule::AllSlides], logic_operator: RuleCombinator::All }
    }
}

impl Validate for CompletionConfig {
    fn validate(&self, v: &mut Validator) {
        v.each("courseRules", &self.course_rules, 20);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BranchStep {
    pub scene_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_id: Option<Id>,
}

impl Validate for BranchStep {
    fn validate(&self, _: &mut Validator) {}
}

/// A named route through the course, taken when its entry conditions hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BranchingPath {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub steps: Vec<BranchStep>,
    #[serde(default)]
    pub entry_conditions: Vec<Condition>,
    #[serde(default)]
    pub is_default: bool,
}

impl Validate for BranchingPath {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.opt_max_len("description", &self.description, MAX_TEXT);
        v.count("steps", self.steps.len(), 1, MAX_ITEMS);
        v.each("entryConditions", &self.entry_conditions, 20);
    }
}

// ---------------------------------------------------------------------------
// Screen recording, TTS, freeform interactions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ScreenRecordingMode {
    Demo,
    Try,
    Test,
    Video,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FrameHotspot {
    pub id: Id,
    pub frame: u32,
    pub position: Position,
    pub size: Size,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<LocalizedString>,
    #[serde(default = "d::t")]
    pub is_correct: bool,
}

impl Validate for FrameHotspot {
    fn validate(&self, v: &mut Validator) {
        v.nested("size", &self.size);
        v.nested("feedback", &self.feedback);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScreenRecording {
    pub id: Id,
    pub mode: ScreenRecordingMode,
    pub video_asset_id: Id,
    #[serde(default)]
    pub hotspots: Vec<FrameHotspot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captions: Option<BTreeMap<LocaleKey, CaptionSrc>>,
    pub width: f64,
    pub height: f64,
}

impl Validate for ScreenRecording {
    fn validate(&self, v: &mut Validator) {
        v.each("hotspots", &self.hotspots, MAX_ITEMS);
        v.positive("width", self.width);
        v.positive("height", self.height);
    }
}

fn default_voice() -> String {
    "default".into()
}

fn en() -> LocaleKey {
    LocaleKey::try_from("en").unwrap()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TtsConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Platform voice name; printable ASCII only.
    #[serde(default = "default_voice")]
    pub voice: String,
    #[serde(default = "en")]
    pub locale: LocaleKey,
    #[serde(default = "d::one")]
    pub rate: f64,
    #[serde(default = "d::one")]
    pub pitch: f64,
    /// Speak the slide notes when `text` is absent.
    #[serde(default = "d::t")]
    pub use_notes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_asset_id: Option<Id>,
}

impl Validate for TtsConfig {
    fn validate(&self, v: &mut Validator) {
        v.len_between("voice", &self.voice, 1, MAX_NAME);
        if !self.voice.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            v.error("voice", "must be printable ASCII");
        }
        v.range("rate", self.rate, 0.25, 4.0);
        v.range("pitch", self.pitch, 0.0, 2.0);
        v.opt_max_len("text", &self.text, MAX_CONTENT);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BlockChoice {
    pub block_id: Id,
    #[serde(default)]
    pub correct: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BlockDragItem {
    pub block_id: Id,
    pub target_zone: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FreeformZone {
    pub id: String,
    pub label: LocalizedString,
}

/// Turns a slide's own blocks into an assessed interaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum FreeformInteraction {
    PickOne { choices: Vec<BlockChoice> },
    PickMany { choices: Vec<BlockChoice> },
    TextEntry {
        input_block_id: Id,
        accepted_answers: Vec<String>,
        #[serde(default)]
        case_sensitive: bool,
    },
    DragDrop { items: Vec<BlockDragItem>, zones: Vec<FreeformZone> },
    Hotspot { correct_block_ids: Vec<Id> },
    Sequence { ordered_block_ids: Vec<Id> },
}

impl FreeformInteraction {
    /// Every slide block id this interaction depends on.
    pub fn block_ids(&self) -> Vec<&Id> {
        match self {
            FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices } => {
                choices.iter().map(|c| &c.block_id).collect()
            }
            FreeformInteraction::TextEntry { input_block_id, .. } => vec![input_block_id],
            FreeformInteraction::DragDrop { items, .. } => items.iter().map(|i| &i.block_id).collect(),
            FreeformInteraction::Hotspot { correct_block_ids } => correct_block_ids.iter().collect(),
            FreeformInteraction::Sequence { ordered_block_ids } => ordered_block_ids.iter().collect(),
        }
    }
}

impl Validate for FreeformInteraction {
    fn validate(&self, v: &mut Validator) {
        match self {
            FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices } => {
                v.count("choices", choices.len(), 2, 50)
            }
            FreeformInteraction::TextEntry { accepted_answers, .. } => {
                v.count("acceptedAnswers", accepted_answers.len(), 1, 50);
                for a in accepted_answers {
                    v.len_between("acceptedAnswers", a, 1, MAX_NAME);
                }
            }
            FreeformInteraction::DragDrop { items, zones } => {
                v.count("items", items.len(), 1, 50);
                v.count("zones", zones.len(), 1, 20);
                for z in zones {
                    v.max_len("zones", &z.id, MAX_NAME);
                    v.nested("zones", &z.label);
                }
                for it in items {
                    if !zones.iter().any(|z| z.id == it.target_zone) {
                        v.error("items", format!("no zone with id \"{}\"", it.target_zone));
                    }
                }
            }
            FreeformInteraction::Hotspot { correct_block_ids } => {
                v.count("correctBlockIds", correct_block_ids.len(), 1, 50)
            }
            FreeformInteraction::Sequence { ordered_block_ids } => {
                v.count("orderedBlockIds", ordered_block_ids.len(), 2, 50)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "00000001-0000-4000-8000-000000000000";

    /// Entries written before `repeat`, `alternate` and `origin` existed
    /// decode to one plain play and serialise back unchanged.
    #[test]
    fn timeline_entry_defaults_keep_old_documents() {
        let raw = json!({ "objectId": ID, "startTime": 0.0, "duration": 500.0, "animation": "fadeIn", "easing": "ease" });
        let e: TimelineEntry = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!((e.repeat, e.alternate, e.origin), (1, false, None));
        assert_eq!(serde_json::to_value(&e).unwrap(), raw);
        assert!(e.check().is_ok());

        let looped: TimelineEntry = serde_json::from_value(json!({
            "objectId": ID, "startTime": 0, "duration": 500, "animation": "pulse",
            "repeat": 3, "alternate": true, "origin": "bottom-left"
        }))
        .unwrap();
        assert_eq!(looped.total_duration(), 1500.0);
        assert_eq!(looped.origin.map(Origin::css), Some("0% 100%"));
        for bad in [0, MAX_REPEAT + 1] {
            let mut e = looped.clone();
            e.repeat = bad;
            assert!(e.check().is_err(), "repeat {bad}");
        }
    }

    #[test]
    fn trigger_round_trip() {
        let raw = json!({
            "id": ID,
            "event": { "type": "click", "targetId": ID },
            "conditions": [{ "variableId": ID, "operator": ">=", "value": 3 }],
            "actions": [
                { "type": "setVariable", "variableId": ID, "value": true, "operator": "toggle" },
                { "type": "openUrl", "url": "https://example.com" },
                { "type": "nextSlide" }
            ]
        });
        let t: Trigger = serde_json::from_value(raw.clone()).unwrap();
        assert!(t.enabled);
        assert!(t.check().is_ok());
        assert_eq!(t.conditions[0].operator, ComparisonOperator::Ge);
        let back: Trigger = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn javascript_open_url_is_rejected() {
        let t: Trigger = serde_json::from_value(json!({
            "id": ID, "event": { "type": "slideStart" },
            "actions": [{ "type": "openUrl", "url": "javascript:alert(1)" }]
        }))
        .unwrap();
        let errs = t.check().unwrap_err().0;
        assert_eq!(errs[0].path, "/actions/0/url");
    }

    #[test]
    fn question_rules() {
        let q: Question = serde_json::from_value(json!({
            "id": ID, "type": "multiple-choice", "prompt": { "en": "Pick" },
            "choices": [
                { "id": ID, "text": { "en": "A" } },
                { "id": ID, "text": { "en": "B" } }
            ]
        }))
        .unwrap();
        assert_eq!(q.base.points, 10.0);
        let errs = q.check().unwrap_err().0;
        assert!(errs.iter().any(|i| i.message.contains("at least one choice")));

        let fib: Result<Question, _> = serde_json::from_value(json!({
            "id": ID, "type": "fill-in-blank", "prompt": { "en": "?" },
            "acceptedAnswers": [{ "value": "" }]
        }));
        assert!(fib.unwrap().check().is_err());
    }

    /// Pins the per-kind checks in `impl Validate for Question`, with every
    /// issue's path and message.
    #[test]
    fn per_kind_question_issues() {
        let long = "z".repeat(MAX_NAME + 1);
        let samples = [
            json!({ "type": "multiple-choice", "choices": [{ "id": ID, "text": { "en": "A" } }] }),
            json!({ "type": "matching", "pairs": [{ "id": ID, "prompt": {}, "match": {} }] }),
            json!({ "type": "fill-in-blank", "acceptedAnswers": [] }),
            json!({ "type": "drag-drop", "items": [], "zones": [] }),
            json!({ "type": "drag-drop",
                "items": [{ "id": ID, "label": {}, "zone": "left" }, { "id": ID, "label": {}, "zone": long },
                          { "id": ID, "label": {}, "zone": "right" }],
                "zones": [{ "id": "left", "label": {} }, { "id": long, "label": {} }] }),
        ];
        let mut got = Vec::new();
        for (i, mut raw) in samples.into_iter().enumerate() {
            raw["id"] = json!(ID);
            raw["prompt"] = json!({ "en": "?" });
            let q: Question = serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
            let mut v = Validator::default();
            v.nested(&i.to_string(), &q);
            got.extend(v.issues().iter().map(|i| i.to_string()));
        }
        let too_long = format!("must be at most {MAX_NAME} characters (got {})", MAX_NAME + 1);
        let want = [
            "/0/choices: must have 2..=50 items (got 1)".to_string(),
            "/0/choices: at least one choice must be correct".to_string(),
            "/1/pairs: must have 2..=50 items (got 1)".to_string(),
            "/2/acceptedAnswers: must have 1..=50 items (got 0)".to_string(),
            "/3/items: must have 1..=50 items (got 0)".to_string(),
            "/3/zones: must have 1..=20 items (got 0)".to_string(),
            format!("/4/items/1/zone: {too_long}"),
            "/4/items/2/zone: no drop zone with id \"right\"".to_string(),
            format!("/4/zones/1/id: {too_long}"),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn variable_default_must_match_type() {
        let var: Variable = serde_json::from_value(json!({
            "id": ID, "name": "score", "type": "number", "defaultValue": "zero"
        }))
        .unwrap();
        assert!(var.check().is_err());
    }
}
