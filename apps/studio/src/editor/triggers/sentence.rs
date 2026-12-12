//! A trigger as a sentence a course designer can read: "Jump to slide
//! Results — when the user clicks Button 1 — if score ≥ 80". Each part is a
//! list of segments so the pane can emphasise names and flag references
//! that no longer resolve.

use scormcraft_core::schema::{
    ComparisonOperator, Condition, FeedbackStyle, LinkTarget, LogicOperator, NavDirection, SetOperator, SwipeDirection,
    Trigger, TriggerAction, TriggerEvent, BUILTIN_STATES,
};
use scormcraft_core::Id;

use crate::i18n::tr;
use crate::trf;

use super::lookup::{number, seconds, value_text, Lookup};

/// One piece of a sentence.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    /// Plain wording.
    Text(String),
    /// The name of something the trigger points at.
    Name(String),
    /// A reference that resolves to nothing; holds what kind of thing it was.
    Missing(&'static str),
}

/// Segments of one phrase.
pub type Phrase = Vec<Seg>;

fn t(s: &str) -> Seg {
    Seg::Text(s.to_owned())
}

fn name(s: impl Into<String>) -> Seg {
    Seg::Name(s.into())
}

/// A name looked up, or a `Missing` marker for what it should have been.
fn found(name_of: Option<String>, what: &'static str) -> Seg {
    name_of.map_or(Seg::Missing(what), Seg::Name)
}

/// The phrase as plain text; missing references read "(missing layer)".
pub fn plain(phrase: &[Seg]) -> String {
    phrase
        .iter()
        .map(|s| match s {
            Seg::Text(x) | Seg::Name(x) => x.clone(),
            Seg::Missing(what) => trf!("(missing {what})", what = kind_label(what)),
        })
        .collect()
}

/// The kinds of dangling reference in `phrases`, once each, in order.
fn missing_kinds(phrases: &[&[Seg]]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in phrases.iter().flat_map(|p| p.iter()) {
        if let Seg::Missing(w) = s {
            if !out.contains(w) {
                out.push(w);
            }
        }
    }
    out
}

/// The whole trigger, part by part.
#[derive(Debug, Clone, PartialEq)]
pub struct Sentence {
    pub actions: Vec<Phrase>,
    pub when: Phrase,
    /// Empty when the trigger has no conditions.
    pub conditions: Phrase,
}

impl Sentence {
    pub fn of(trigger: &Trigger, lookup: &Lookup) -> Self {
        Self {
            actions: trigger.actions.iter().map(|a| action_phrase(a, lookup)).collect(),
            when: event_phrase(&trigger.event, lookup),
            conditions: all_conditions_phrase(trigger, lookup),
        }
    }

    /// Kinds of dangling reference anywhere in the sentence.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut all: Vec<&[Seg]> = self.actions.iter().map(Vec::as_slice).collect();
        all.push(&self.when);
        all.push(&self.conditions);
        missing_kinds(&all)
    }

    /// "Do this, then that — when … — if …" as one string.
    pub fn to_plain(&self) -> String {
        let mut s = self.actions.iter().map(|a| plain(a)).collect::<Vec<_>>().join(tr(", then "));
        s.push_str(" — ");
        s.push_str(&plain(&self.when));
        if !self.conditions.is_empty() {
            s.push_str(" — ");
            s.push_str(&plain(&self.conditions));
        }
        s
    }
}

fn object(l: &Lookup, id: &Id) -> Seg {
    found(l.block_label(id), "object")
}

/// A translated template with its `{name}` holes filled by segments, so the
/// whole sentence is translated at once and each language can order the
/// names as its grammar wants.
fn say(template: &str, parts: Vec<(&str, Seg)>) -> Phrase {
    let mut out = Phrase::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(len) = rest[open..].find('}') else { break };
        if open > 0 {
            out.push(t(&rest[..open]));
        }
        let key = &rest[open + 1..open + len];
        if let Some((_, seg)) = parts.iter().find(|(k, _)| *k == key) {
            out.push(seg.clone());
        }
        rest = &rest[open + len + 1..];
    }
    if !rest.is_empty() {
        out.push(t(rest));
    }
    out
}

/// What a dangling reference was, in the studio's language.
pub fn kind_label(what: &'static str) -> &'static str {
    match what {
        "object" => tr("object"),
        "cue point" => tr("cue point"),
        "time" => tr("time"),
        "layer" => tr("layer"),
        "variable" => tr("variable"),
        "motion path" => tr("motion path"),
        "state" => tr("state"),
        "slide" => tr("slide"),
        "scene" => tr("scene"),
        other => other,
    }
}

pub fn event_phrase(event: &TriggerEvent, l: &Lookup) -> Phrase {
    let layer = |id: &Id| found(l.layer_name(id).map(str::to_owned), "layer");
    match event {
        TriggerEvent::Click { target_id } => say(tr("when the user clicks {target}"), vec![("target", object(l, target_id))]),
        TriggerEvent::Hover { target_id } => say(tr("when the user hovers over {target}"), vec![("target", object(l, target_id))]),
        TriggerEvent::SlideStart => say(tr("when the slide starts"), vec![]),
        TriggerEvent::SlideEnd => say(tr("when the slide ends"), vec![]),
        TriggerEvent::TimelineEnd => say(tr("when the timeline ends"), vec![]),
        TriggerEvent::TimelineReach { cue_point_id: Some(id), .. } => {
            say(tr("when the timeline reaches {cue}"), vec![("cue", found(l.cue_label(id), "cue point"))])
        }
        TriggerEvent::TimelineReach { time: Some(ms), layer_id: Some(id), .. } => {
            say(tr("when the timeline of layer {layer} reaches {time}"), vec![("layer", layer(id)), ("time", name(seconds(*ms)))])
        }
        TriggerEvent::TimelineReach { time: Some(ms), .. } => say(tr("when the timeline reaches {time}"), vec![("time", name(seconds(*ms)))]),
        TriggerEvent::TimelineReach { .. } => say(tr("when the timeline reaches {time}"), vec![("time", Seg::Missing("time"))]),
        TriggerEvent::VariableChange { variable_id } => {
            say(tr("when {variable} changes"), vec![("variable", found(l.variable(variable_id).map(|v| v.name.clone()), "variable"))])
        }
        TriggerEvent::MediaComplete { object_id } => say(tr("when {object} finishes playing"), vec![("object", object(l, object_id))]),
        TriggerEvent::MotionComplete { path_id } => {
            say(tr("when {path} finishes"), vec![("path", found(l.path_label(path_id), "motion path"))])
        }
        TriggerEvent::StateChange { target_id, state: Some(state) } => {
            say(tr("when {target} changes to state {state}"), vec![("target", object(l, target_id)), ("state", name(state.clone()))])
        }
        TriggerEvent::StateChange { target_id, state: None } => say(tr("when {target} changes state"), vec![("target", object(l, target_id))]),
        TriggerEvent::LayerStart { layer_id } => say(tr("when layer {layer} is shown"), vec![("layer", layer(layer_id))]),
        TriggerEvent::NextButton => say(tr("when the user presses Next"), vec![]),
        TriggerEvent::PrevButton => say(tr("when the user presses Previous"), vec![]),
        TriggerEvent::DragDrop { source_id, target_id } => {
            say(tr("when {source} is dropped on {target}"), vec![("source", object(l, source_id)), ("target", object(l, target_id))])
        }
        TriggerEvent::KeyPress { key } => say(tr("when the user presses {key}"), vec![("key", name(key_label(key)))]),
        TriggerEvent::Swipe { direction } => say(swipe_sentence(*direction), vec![]),
        TriggerEvent::QuizPass { .. } => say(tr("when the learner answers correctly"), vec![]),
        TriggerEvent::QuizFail { .. } => say(tr("when the learner answers incorrectly"), vec![]),
    }
}

/// A key as it reads: a space is "Space", letters are upper-cased.
pub fn key_label(key: &str) -> String {
    match key {
        " " => tr("Space").to_owned(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.to_owned(),
    }
}

/// The whole sentence for a swipe, so each language words it in one piece.
fn swipe_sentence(d: SwipeDirection) -> &'static str {
    match d {
        SwipeDirection::Left => tr("when the user swipes left"),
        SwipeDirection::Right => tr("when the user swipes right"),
        SwipeDirection::Up => tr("when the user swipes up"),
        SwipeDirection::Down => tr("when the user swipes down"),
    }
}

/// The direction as a stable key (not shown).
pub fn swipe_label(d: SwipeDirection) -> &'static str {
    match d {
        SwipeDirection::Left => "left",
        SwipeDirection::Right => "right",
        SwipeDirection::Up => "up",
        SwipeDirection::Down => "down",
    }
}

/// Whether `state` is one the block can be switched to.
pub fn state_exists(l: &Lookup, block: &Id, state: &str) -> Option<bool> {
    l.block(block).map(|b| BUILTIN_STATES.contains(&state) || b.base.states.iter().any(|s| s.name == state))
}

pub fn action_phrase(action: &TriggerAction, l: &Lookup) -> Phrase {
    let layer = |id: &Id| found(l.layer_name(id).map(str::to_owned), "layer");
    let var = |id: &Id| found(l.variable(id).map(|v| v.name.clone()), "variable");
    match action {
        TriggerAction::GoToSlide { slide_id } => {
            say(tr("Jump to slide {slide}"), vec![("slide", found(l.slide_name(slide_id).map(str::to_owned), "slide"))])
        }
        TriggerAction::GoToScene { scene_id } => {
            say(tr("Jump to scene {scene}"), vec![("scene", found(l.scene_name(scene_id).map(str::to_owned), "scene"))])
        }
        TriggerAction::NextSlide => say(tr("Go to the next slide"), vec![]),
        TriggerAction::PrevSlide => say(tr("Go back to the previous slide"), vec![]),
        TriggerAction::ShowLayer { layer_id } => say(tr("Show layer {layer}"), vec![("layer", layer(layer_id))]),
        TriggerAction::HideLayer { layer_id } => say(tr("Hide layer {layer}"), vec![("layer", layer(layer_id))]),
        TriggerAction::ToggleLayer { layer_id } => say(tr("Toggle layer {layer}"), vec![("layer", layer(layer_id))]),
        TriggerAction::SetVariable { variable_id, value, operator } => {
            let parts = vec![("variable", var(variable_id)), ("value", name(value_text(value)))];
            match operator {
                SetOperator::Set => say(tr("Set {variable} to {value}"), parts),
                SetOperator::Add => say(tr("Add {value} to {variable}"), parts),
                SetOperator::Subtract => say(tr("Subtract {value} from {variable}"), parts),
                SetOperator::Multiply => say(tr("Multiply {variable} by {value}"), parts),
                SetOperator::Divide => say(tr("Divide {variable} by {value}"), parts),
                SetOperator::Toggle => say(tr("Toggle {variable}"), parts),
            }
        }
        TriggerAction::SubmitResults => say(tr("Submit results"), vec![]),
        TriggerAction::ExitCourse => say(tr("Exit the course"), vec![]),
        TriggerAction::PlayMedia { object_id } => say(tr("Play {object}"), vec![("object", object(l, object_id))]),
        TriggerAction::PauseMedia { object_id } => say(tr("Pause {object}"), vec![("object", object(l, object_id))]),
        TriggerAction::StopMedia { object_id } => say(tr("Stop {object}"), vec![("object", object(l, object_id))]),
        TriggerAction::PauseTimeline => say(tr("Pause the timeline"), vec![]),
        TriggerAction::ResumeTimeline => say(tr("Resume the timeline"), vec![]),
        TriggerAction::RestartTimeline => say(tr("Restart the timeline"), vec![]),
        TriggerAction::OpenUrl { url, target } => {
            let template = if *target == LinkTarget::Current { tr("Open {url} in this tab") } else { tr("Open {url}") };
            say(template, vec![("url", name(url.clone()))])
        }
        TriggerAction::PlayAudio { src } => say(tr("Play audio {src}"), vec![("src", name(src.as_str()))]),
        TriggerAction::ShowFeedback { message, style } => {
            let text = message.0.values().next().cloned().unwrap_or_default();
            let template = match style {
                FeedbackStyle::Success => tr("Show a success message {text}"),
                FeedbackStyle::Error => tr("Show an error message {text}"),
                FeedbackStyle::Info => tr("Show an info message {text}"),
            };
            say(template, vec![("text", name(format!("“{text}”")))])
        }
        TriggerAction::AddClass { target_id, class_name } => {
            say(tr("Add class {class} to {target}"), vec![("class", name(class_name.clone())), ("target", object(l, target_id))])
        }
        TriggerAction::SetState { target_id, state } => {
            let state_seg = if state_exists(l, target_id, state) == Some(false) { Seg::Missing("state") } else { name(state.clone()) };
            say(tr("Change {target} to state {state}"), vec![("target", object(l, target_id)), ("state", state_seg)])
        }
        TriggerAction::MoveAlongPath { path_id } => {
            say(tr("Move along {path}"), vec![("path", found(l.path_label(path_id), "motion path"))])
        }
        TriggerAction::OpenLightbox { slide_id } => {
            say(tr("Show slide {slide} in a lightbox"), vec![("slide", found(l.slide_name(slide_id).map(str::to_owned), "slide"))])
        }
        TriggerAction::RestartCourse => say(tr("Restart the course"), vec![]),
        TriggerAction::ReviewQuiz => say(tr("Review the quiz"), vec![]),
        TriggerAction::LockNavigation { direction } => say(
            match direction {
                NavDirection::Next => tr("Lock forward navigation"),
                NavDirection::Prev => tr("Lock backward navigation"),
                NavDirection::Both => tr("Lock all navigation"),
            },
            vec![],
        ),
        TriggerAction::UnlockNavigation { direction } => say(
            match direction {
                NavDirection::Next => tr("Unlock forward navigation"),
                NavDirection::Prev => tr("Unlock backward navigation"),
                NavDirection::Both => tr("Unlock all navigation"),
            },
            vec![],
        ),
    }
}

/// The symbol for a comparison.
pub fn operator_symbol(op: ComparisonOperator) -> &'static str {
    match op {
        ComparisonOperator::Eq => "=",
        ComparisonOperator::Ne => "≠",
        ComparisonOperator::Gt => ">",
        ComparisonOperator::Lt => "<",
        ComparisonOperator::Ge => "≥",
        ComparisonOperator::Le => "≤",
    }
}

/// "if score ≥ 80 and done = true". Empty without conditions.
pub fn conditions_phrase(conditions: &[Condition], l: &Lookup) -> Phrase {
    let mut out = Phrase::new();
    for (i, c) in conditions.iter().enumerate() {
        let template = if i == 0 {
            tr("if {variable} {operator} {value}")
        } else {
            match c.logic_operator.unwrap_or(LogicOperator::And) {
                LogicOperator::And => tr(" and {variable} {operator} {value}"),
                LogicOperator::Or => tr(" or {variable} {operator} {value}"),
            }
        };
        let value = match &c.compare_variable_id {
            Some(other) => found(l.variable(other).map(|v| v.name.clone()), "variable"),
            None => name(value_text(&c.value)),
        };
        out.extend(say(
            template,
            vec![
                ("variable", found(l.variable(&c.variable_id).map(|v| v.name.clone()), "variable")),
                ("operator", t(operator_symbol(c.operator))),
                ("value", value),
            ],
        ));
    }
    out
}

/// "if score ≥ 80 and Button 1 is in state Active": the variable conditions,
/// then the object states. Empty without either.
pub fn all_conditions_phrase(trigger: &Trigger, l: &Lookup) -> Phrase {
    let mut out = conditions_phrase(&trigger.conditions, l);
    for (i, c) in trigger.state_conditions.iter().enumerate() {
        let first = out.is_empty() && i == 0;
        let template = match (first, c.negate) {
            (true, false) => tr("if {target} is in state {state}"),
            (true, true) => tr("if {target} is not in state {state}"),
            (false, false) => tr(" and {target} is in state {state}"),
            (false, true) => tr(" and {target} is not in state {state}"),
        };
        let state = if state_exists(l, &c.target_id, &c.state) == Some(false) { Seg::Missing("state") } else { name(c.state.clone()) };
        out.extend(say(template, vec![("target", object(l, &c.target_id)), ("state", state)]));
    }
    out
}

/// A time for display next to a time field: "2.5 s", "1 min 30 s".
pub fn time_hint(ms: f64) -> String {
    if ms >= 60_000.0 {
        trf!("{min} min {sec} s", min = (ms / 60_000.0).floor(), sec = number(((ms % 60_000.0) / 1000.0).round()))
    } else {
        seconds(ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::triggers::lookup::fixture::{course, id};
    use scormcraft_core::schema::ScalarValue;

    fn trigger(event: TriggerEvent, actions: Vec<TriggerAction>) -> Trigger {
        Trigger { id: id(100), name: None, event, conditions: vec![], state_conditions: vec![], actions, once: false, enabled: true }
    }

    fn sentence(t: &Trigger) -> Sentence {
        let c = course();
        let slide = c.find_slide(&id(3)).unwrap();
        Sentence::of(t, &Lookup::new(&c, slide))
    }

    #[test]
    fn jump_on_click_with_condition() {
        let mut tr = trigger(TriggerEvent::Click { target_id: id(4) }, vec![TriggerAction::GoToSlide { slide_id: id(7) }]);
        tr.conditions.push(Condition {
            variable_id: id(50),
            operator: ComparisonOperator::Ge,
            value: ScalarValue::Number(80.0),
            logic_operator: None,
            compare_variable_id: None,
        });
        assert_eq!(sentence(&tr).to_plain(), "Jump to slide Done — when the user clicks Start — if score ≥ 80");
    }

    #[test]
    fn storyline_style_triggers_read_naturally() {
        let tr = trigger(TriggerEvent::NextButton, vec![TriggerAction::OpenLightbox { slide_id: id(7) }]);
        assert_eq!(sentence(&tr).to_plain(), "Show slide Done in a lightbox — when the user presses Next");
        let mut tr = trigger(TriggerEvent::StateChange { target_id: id(4), state: Some("Down".into()) }, vec![TriggerAction::RestartCourse]);
        tr.state_conditions.push(scormcraft_core::schema::StateCondition { target_id: id(9), state: "hover".into(), negate: true });
        assert_eq!(
            sentence(&tr).to_plain(),
            "Restart the course — when Start changes to state Down — if Button 2 is not in state hover"
        );
    }

    #[test]
    fn several_actions_read_in_order() {
        let tr = trigger(
            TriggerEvent::SlideStart,
            vec![
                TriggerAction::SetVariable { variable_id: id(50), value: ScalarValue::Number(5.0), operator: SetOperator::Add },
                TriggerAction::ShowLayer { layer_id: id(5) },
            ],
        );
        assert_eq!(sentence(&tr).to_plain(), "Add 5 to score, then Show layer Popup — when the slide starts");
    }

    #[test]
    fn conditions_join_with_their_logic_operator() {
        let c = course();
        let slide = c.find_slide(&id(3)).unwrap();
        let conds = vec![
            Condition { variable_id: id(50), operator: ComparisonOperator::Lt, value: ScalarValue::Number(3.0), logic_operator: None, compare_variable_id: None },
            Condition {
                variable_id: id(51),
                operator: ComparisonOperator::Eq,
                value: ScalarValue::Bool(true),
                logic_operator: Some(LogicOperator::Or),
                compare_variable_id: None,
            },
        ];
        assert_eq!(plain(&conditions_phrase(&conds, &Lookup::new(&c, slide))), "if score < 3 or done = true");
    }

    #[test]
    fn deleted_targets_are_flagged_not_hidden() {
        let tr = trigger(TriggerEvent::Click { target_id: id(99) }, vec![TriggerAction::ShowLayer { layer_id: id(98) }]);
        let s = sentence(&tr);
        assert_eq!(s.to_plain(), "Show layer (missing layer) — when the user clicks (missing object)");
        assert_eq!(s.missing(), vec!["layer", "object"]);
    }

    #[test]
    fn unknown_state_is_flagged_and_builtin_is_not() {
        let known = trigger(TriggerEvent::SlideStart, vec![TriggerAction::SetState { target_id: id(4), state: "hover".into() }]);
        assert!(sentence(&known).missing().is_empty());
        let unknown = trigger(TriggerEvent::SlideStart, vec![TriggerAction::SetState { target_id: id(4), state: "glowing".into() }]);
        assert_eq!(sentence(&unknown).missing(), vec!["state"]);
    }

    #[test]
    fn keys_and_times_read_naturally() {
        assert_eq!(key_label(" "), "Space");
        assert_eq!(key_label("a"), "A");
        assert_eq!(key_label("Enter"), "Enter");
        let tr = trigger(TriggerEvent::TimelineReach { cue_point_id: None, time: Some(2500.0), layer_id: None }, vec![TriggerAction::NextSlide]);
        assert_eq!(sentence(&tr).to_plain(), "Go to the next slide — when the timeline reaches 2.5 s");
        assert_eq!(time_hint(90_000.0), "1 min 30 s");
    }
}
