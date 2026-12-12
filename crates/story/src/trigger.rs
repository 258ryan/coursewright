//! Storyline triggers into SCORMCraft triggers.
//!
//! A Storyline trigger is `<trig>` holding a `<data>` element: an event
//! (`OnClick`, `OnStart` ...), an action (`jumpToSlide`, `adjustVar` ...)
//! with its arguments spread over child elements, and a list of conditions.
//! Those that SCORMCraft cannot express are dropped and counted in the notes.

use scormcraft_core::schema::{
    ComparisonOperator, Condition, LinkTarget, LogicOperator, NavDirection, ScalarValue, SetOperator, StateCondition, Trigger, TriggerAction,
    TriggerEvent,
};
use scormcraft_core::Id;
use roxmltree::Node;

use crate::ctx::{Owner, Pending, Placed, Scope, Shared};
use crate::shapes::state_name;
use crate::story::VarType;
use crate::xml::{attr, child, children, descendants, duration_ms, flag, guid, num};

/// Most characters of a web address quoted in a note.
const URL_IN_NOTE: usize = 60;
/// What Storyline writes for "no cue point": the trigger is timed.
const NO_CUE_POINT: &str = "-2147483648";

pub fn convert(sh: &mut Shared, sc: &Scope, p: &Pending) -> Vec<Trigger> {
    // Storyline's own placeholder on question slides ("fakeTrigger"), which
    // it never runs.
    if p.trig.attribute("type") == Some("internal") && p.trig.attribute("name") == Some("fakeTrigger") {
        return Vec::new();
    }
    let Some(data) = child(p.trig, "data") else { return Vec::new() };
    // A slide's "when the state of these objects changes to ..." is one
    // trigger per object; every other trigger has the one event.
    let events: Vec<(TriggerEvent, Option<Id>)> = match watched(sh, sc, &p.owner, data) {
        Some(ids) => {
            let state = child(data, "shape").and_then(|s| attr(s, "stateName")).map(state_name);
            ids.into_iter().map(|id| (TriggerEvent::StateChange { target_id: id.clone(), state: state.clone() }, Some(id))).collect()
        }
        None => event(sh, sc, &p.owner, data).map(|e| (e, None)).into_iter().collect(),
    };
    if events.is_empty() {
        return Vec::new();
    }
    let Some((conditions, state_conditions)) = conditions(sh, sc, p.trig) else { return Vec::new() };
    let mut out = Vec::new();
    for (event, changed) in events {
        let actions = actions(sh, sc, &p.owner, data, changed.as_ref());
        if actions.is_empty() || is_the_default(sc, &event, &conditions, &state_conditions, &actions) {
            continue;
        }
        out.push(Trigger {
            id: Id::with_prefix("trigger"),
            name: attr(p.trig, "name").map(|n| n.chars().take(scormcraft_core::limits::MAX_NAME).collect()),
            event,
            conditions: conditions.clone(),
            state_conditions: state_conditions.clone(),
            actions,
            once: false,
            enabled: flag(data, "enabled").unwrap_or(true),
        });
    }
    out
}

/// The objects a slide or layer trigger on "state changed" watches, which it
/// lists as `stateLst`. `None` for any other trigger.
fn watched(sh: &mut Shared, sc: &Scope, owner: &Owner, data: Node) -> Option<Vec<Id>> {
    if data.attribute("event") != Some("OnStateChange") || matches!(owner, Owner::Object(_)) {
        return None;
    }
    let listed: Vec<&str> = child(data, "shape").and_then(|s| child(s, "stateLst")).map(|l| children(l, "g").filter_map(|g| g.text()).map(str::trim).collect()).unwrap_or_default();
    let ids: Vec<Id> = listed.iter().filter_map(|g| sc.shapes.get(*g)).map(|p| p.id.clone()).collect();
    if ids.is_empty() {
        sh.notes.count("triggers on a change of state of objects that are not on the slide were skipped");
    }
    Some(ids)
}

/// A trigger on the Next (or Previous) button that only goes on to the next
/// (or previous) slide does what the button does anyway.
fn is_the_default(sc: &Scope, event: &TriggerEvent, conditions: &[Condition], states: &[StateCondition], actions: &[TriggerAction]) -> bool {
    if !conditions.is_empty() || !states.is_empty() {
        return false;
    }
    match (event, actions) {
        (TriggerEvent::NextButton, [TriggerAction::NextSlide]) | (TriggerEvent::PrevButton, [TriggerAction::PrevSlide]) => true,
        (TriggerEvent::NextButton, [TriggerAction::GoToSlide { slide_id }]) => sc.next_slide.as_ref() == Some(slide_id),
        (TriggerEvent::PrevButton, [TriggerAction::GoToSlide { slide_id }]) => sc.previous_slide.as_ref() == Some(slide_id),
        _ => false,
    }
}

fn event(sh: &mut Shared, sc: &Scope, owner: &Owner, data: Node) -> Option<TriggerEvent> {
    let name = data.attribute("event").unwrap_or_default();
    let ev = match (owner, name) {
        (Owner::Object(o), "OnClick") => TriggerEvent::Click { target_id: o.id.clone() },
        (Owner::Object(o), "OnMouseOver" | "OnMouseEnter" | "OnMouseHover" | "OnHover") => TriggerEvent::Hover { target_id: o.id.clone() },
        (_, "OnNextButtonClick") => TriggerEvent::NextButton,
        (_, "OnPrevButtonClick" | "OnPreviousButtonClick") => TriggerEvent::PrevButton,
        // A layer's "when the timeline starts" is when the layer is shown.
        (Owner::Layer(id, _), "OnStart") => TriggerEvent::LayerStart { layer_id: id.clone() },
        (Owner::Slide, "OnStart" | "OnEntersSlide") | (Owner::Object(_), "OnEntersSlide") => TriggerEvent::SlideStart,
        (Owner::Object(o), "OnStart") if o.start_ms <= 0.0 => match &o.layer {
            Some(layer_id) => TriggerEvent::LayerStart { layer_id: layer_id.clone() },
            None => TriggerEvent::SlideStart,
        },
        (Owner::Object(o), "OnStart") => reach(o.layer.clone(), o.start_ms),
        (Owner::Slide, "OnEnd") => TriggerEvent::TimelineEnd,
        (Owner::Layer(id, len), "OnEnd") if *len > 0.0 => reach(Some(id.clone()), *len),
        (Owner::Object(o), "OnEnd") => {
            let at = if o.until_end || o.dur_ms <= 0.0 { o.len_ms } else { o.start_ms + o.dur_ms };
            match (&o.layer, at > 0.0) {
                (None, _) if o.until_end || o.dur_ms <= 0.0 => TriggerEvent::TimelineEnd,
                (_, true) => reach(o.layer.clone(), at),
                _ => {
                    sh.notes.count("triggers that run when an object ends on a layer with no length were skipped");
                    return None;
                }
            }
        }
        (_, "OnTimelineEvent") => {
            // "When the timeline reaches 1.7 s" (Storyline has cue points too).
            let other = child(data, "other");
            let time = other.and_then(|o| attr(o, "time")).and_then(duration_ms);
            let timed = other.and_then(|o| o.attribute("cuePoint")).is_none_or(|c| c == NO_CUE_POINT);
            match (time, timed) {
                (Some(at), true) => match owner {
                    Owner::Layer(id, _) => reach(Some(id.clone()), at),
                    Owner::Object(o) => reach(o.layer.clone(), at),
                    Owner::Slide => reach(None, at),
                },
                _ => {
                    sh.notes.count("triggers that run at a cue point of the timeline were skipped");
                    return None;
                }
            }
        }
        // "When the animation completes": a motion path is the one animation SCORMCraft knows.
        (_, "OnAnimationComplete") if animation_path(sc, data).is_some() => TriggerEvent::MotionComplete { path_id: animation_path(sc, data)? },
        // A slider's value is the variable it is bound to.
        (Owner::Object(Placed { variable: Some(variable_id), .. }), "OnSliderMoves") => TriggerEvent::VariableChange { variable_id: variable_id.clone() },
        (_, "OnVariableValueChange") => {
            let Some((variable_id, _)) = child(data, "other").and_then(|o| guid(o, "varChangeG")).and_then(|g| sh.vars.get(g)).cloned() else {
                sh.notes.count("triggers that run when one of Storyline's own variables changes were skipped");
                return None;
            };
            TriggerEvent::VariableChange { variable_id }
        }
        (Owner::Object(o), "OnStateChange") => {
            let state = child(data, "shape").and_then(|s| attr(s, "stateName")).map(state_name);
            TriggerEvent::StateChange { target_id: o.id.clone(), state }
        }
        // The player's own Next and Previous buttons (and swipes) are slide triggers
        // that Storyline records as a click with a direction.
        (Owner::Slide, "OnClick") if data.attribute("NavigationIntent") == Some("Next") => TriggerEvent::NextButton,
        (Owner::Slide, "OnClick") if data.attribute("NavigationIntent") == Some("Previous") => TriggerEvent::PrevButton,
        // The Submit button already submits the answers.
        (Owner::Slide, "OnClick") if matches!(data.attribute("action"), Some("submitInteraction" | "SubmitQuizSL")) => return None,
        // Anywhere on the slide: a click on the hotspot laid under it all.
        (Owner::Slide, "OnClick") => TriggerEvent::Click { target_id: sc.anywhere.clone() },
        // A sound or video that has played to its end.
        (Owner::Object(o), "OnMediaComplete") => TriggerEvent::MediaComplete { object_id: o.id.clone() },
        (_, other) => {
            sh.notes.count(format!("triggers on the \"{other}\" event were skipped"));
            return None;
        }
    };
    Some(ev)
}

/// The timeline reaches `at` ms, on the layer's own timeline or the slide's.
fn reach(layer_id: Option<Id>, at: f64) -> TriggerEvent {
    TriggerEvent::TimelineReach { cue_point_id: None, time: Some(at), layer_id }
}

/// The motion path an "animation completes" trigger waits for.
fn animation_path(sc: &Scope, data: Node) -> Option<Id> {
    child(data, "other").and_then(|o| guid(o, "animationG")).and_then(|g| sc.paths.get(g)).cloned()
}

fn actions(sh: &mut Shared, sc: &Scope, owner: &Owner, data: Node, changed: Option<&Id>) -> Vec<TriggerAction> {
    let action = data.attribute("action").unwrap_or_default();
    let sub = data.attribute("actSubType").unwrap_or_default();
    let intent = data.attribute("NavigationIntent").unwrap_or_default();
    match action {
        "jumpToSlide" => {
            if let Some(g) = child(data, "slide").and_then(|s| guid(s, "jumpG")) {
                return match sh.slides.get(g) {
                    Some(id) => vec![TriggerAction::GoToSlide { slide_id: id.clone() }],
                    None => {
                        sh.notes.count("jumps to a slide that is not in the file were skipped");
                        Vec::new()
                    }
                };
            }
            if sub == "prev" || intent == "Previous" {
                vec![TriggerAction::PrevSlide]
            } else {
                vec![TriggerAction::NextSlide]
            }
        }
        "LightboxSlide" => {
            let Some(id) = child(data, "slide").and_then(|s| guid(s, "lightBoxG")).and_then(|g| sh.slides.get(g)).cloned() else {
                sh.notes.count("lightboxes that show a slide that is not in the file were skipped");
                return Vec::new();
            };
            sh.lightbox_slides.insert(id.clone());
            vec![TriggerAction::OpenLightbox { slide_id: id }]
        }
        "restartProject" => vec![TriggerAction::RestartCourse],
        "ReviewQuizSL" => vec![TriggerAction::ReviewQuiz],
        "showSubSlide" | "hideSubSlide" => {
            let showing = action == "showSubSlide";
            let target = child(data, "sldLayer").and_then(|l| guid(l, if showing { "showG" } else { "hideG" }));
            // "This layer" is the owner's layer, which is also what a guid
            // of a layer that has since been deleted falls back to.
            let own = match owner {
                Owner::Object(o) => o.layer.clone(),
                Owner::Layer(id, _) => Some(id.clone()),
                Owner::Slide => None,
            };
            let layer = match target.and_then(|g| sc.layers.get(g)) {
                Some(id) => Some(id.clone()),
                None if sub == "me" => own,
                None => None,
            };
            let Some(layer_id) = layer else {
                // "Hide this layer" on an object that is not on a layer (a
                // layout's close button shown with the slide) does nothing
                // in Storyline either.
                if showing || sub != "me" {
                    sh.notes.count("layer triggers with no layer to act on were skipped");
                }
                return Vec::new();
            };
            vec![if showing { TriggerAction::ShowLayer { layer_id } } else { TriggerAction::HideLayer { layer_id } }]
        }
        "jumpToScene" => {
            let named = child(data, "scene").and_then(|s| guid(s, "jumpG"));
            let at = match named {
                Some(g) => sh.scene_ids.iter().position(|(scene, _)| scene == g),
                None if sub == "prev" => sh.scene_at.checked_sub(1),
                None => Some(sh.scene_at + 1),
            };
            // Past the last scene there is nowhere to go, in Storyline too.
            match at.and_then(|i| sh.scene_ids.get(i)) {
                Some((_, id)) => vec![TriggerAction::GoToScene { scene_id: id.clone() }],
                None => Vec::new(),
            }
        }
        "playMedia" | "pauseMedia" | "stopMedia" => {
            let media = child(data, "audio").and_then(|m| guid(m, "playG")).or_else(|| child(data, "video").and_then(|m| guid(m, "playG")));
            let Some(object_id) = media.and_then(|g| sc.shapes.get(g)).map(|p| p.id.clone()) else {
                sh.notes.count("media triggers with no sound or video on the slide were skipped");
                return Vec::new();
            };
            vec![match action {
                "playMedia" => TriggerAction::PlayMedia { object_id },
                "pauseMedia" => TriggerAction::PauseMedia { object_id },
                _ => TriggerAction::StopMedia { object_id },
            }]
        }
        "changeShapeState" => state_change(sh, sc, owner, data, changed),
        "adjustVar" => set_variable(sh, data).into_iter().collect(),
        "jumpToFileUrl" | "jumpToUrl" => open_url(sh, data).into_iter().collect(),
        // Submitting on a question slide submits its answers.
        "SubmitQuizSL" | "submitInteraction" => vec![TriggerAction::SubmitResults],
        "exitProject" => vec![TriggerAction::ExitCourse],
        "Move" => match child(data, "other").and_then(|o| guid(o, "motionPathG")).and_then(|g| sc.paths.get(g)) {
            Some(path_id) => vec![TriggerAction::MoveAlongPath { path_id: path_id.clone() }],
            None => {
                sh.notes.count("moves along a path that is not on the slide were skipped");
                Vec::new()
            }
        },
        other => {
            sh.notes.count(format!("triggers with the \"{other}\" action were skipped"));
            Vec::new()
        }
    }
}

/// `changed` is the object a state-change trigger is about, which is the one to change.
fn state_change(sh: &mut Shared, sc: &Scope, owner: &Owner, data: Node, changed: Option<&Id>) -> Vec<TriggerAction> {
    let Some(shape) = child(data, "shape") else { return Vec::new() };
    if shape.attribute("setstateop").is_some_and(|op| op != "ass") {
        sh.notes.count("state changes other than \"set to\" were skipped");
        return Vec::new();
    }
    let Some(state) = attr(shape, "setStateName") else {
        sh.notes.count("state changes with no state were skipped");
        return Vec::new();
    };
    let state = state_name(state);
    // The object to change is `setStateG` ("change state of Button 2"), which
    // need not be the trigger's owner: a slide's "when the timeline ends,
    // set Button 2 to Normal" has no owner object at all.
    if let Some(g) = guid(shape, "setStateG") {
        return match sc.shapes.get(g) {
            Some(p) => set_state(sh, sc, p.id.clone(), &state).into_iter().collect(),
            None => {
                sh.notes.count("state changes to an object SCORMCraft doesn't have (such as the player's Next button) were skipped");
                Vec::new()
            }
        };
    }
    if let Some(id) = changed {
        return set_state(sh, sc, id.clone(), &state).into_iter().collect();
    }
    let listed = child(shape, "stateLst").map_or(0, |l| children(l, "g").count());
    let mut targets: Vec<Id> = child(shape, "stateLst")
        .map(|l| children(l, "g").filter_map(|g| g.text()).filter_map(|g| sc.shapes.get(g.trim()).map(|p| p.id.clone())).collect())
        .unwrap_or_default();
    if targets.is_empty() {
        let sub = data.attribute("actSubType").unwrap_or_default();
        match owner {
            Owner::Object(o) => targets.push(o.id.clone()),
            // A copied trigger can still name the objects of the slide it was copied from.
            _ if listed > 0 => sh.notes.count("state changes to objects that are not on the slide (a copied trigger can name another slide's) were skipped"),
            // On a slide or layer, "Next" and "Previous" are the player's own
            // buttons: disabled, they are locked; back to normal, unlocked.
            _ if matches!(sub, "next" | "prev") => return navigation_button(sh, sub, &state),
            _ => sh.notes.count("state changes with no object to change were skipped"),
        }
    }
    targets.into_iter().filter_map(|t| set_state(sh, sc, t, &state)).collect()
}

/// A state change of the player's Next or Previous button.
fn navigation_button(sh: &mut Shared, sub: &str, state: &str) -> Vec<TriggerAction> {
    let direction = if sub == "prev" { NavDirection::Prev } else { NavDirection::Next };
    match state {
        "disabled" => vec![TriggerAction::LockNavigation { direction }],
        "normal" => vec![TriggerAction::UnlockNavigation { direction }],
        _ => {
            sh.notes.count("state changes of the player's Next and Previous buttons other than Disabled and Normal were skipped");
            Vec::new()
        }
    }
}

fn set_state(sh: &mut Shared, sc: &Scope, target: Id, state: &str) -> Option<TriggerAction> {
    let known = scormcraft_core::schema::BUILTIN_STATES.contains(&state) || sc.states.get(&target).is_some_and(|s| s.iter().any(|x| x == state));
    if !known {
        sh.notes.count("state changes to a state the object does not have were skipped");
        return None;
    }
    Some(TriggerAction::SetState { target_id: target, state: state.to_owned() })
}

fn set_variable(sh: &mut Shared, data: Node) -> Option<TriggerAction> {
    let other = child(data, "other")?;
    let Some((id, kind)) = guid(other, "varG").and_then(|g| sh.vars.get(g)).cloned() else {
        sh.notes.count("changes to Storyline's own variables were skipped");
        return None;
    };
    if flag(other, "useVar") == Some(true) {
        sh.notes.count("variables set from another variable were skipped");
        return None;
    }
    let operator = match other.attribute("op").unwrap_or("ass") {
        "ass" => SetOperator::Set,
        "add" => SetOperator::Add,
        "sub" | "minus" => SetOperator::Subtract,
        "mul" => SetOperator::Multiply,
        "div" => SetOperator::Divide,
        "toggle" | "tog" => SetOperator::Toggle,
        op => {
            sh.notes.count(format!("variable changes with the \"{op}\" operation were skipped"));
            return None;
        }
    };
    let value = match kind {
        VarType::Number => ScalarValue::Number(num(other, "dblVal").unwrap_or(0.0)),
        VarType::Text => ScalarValue::String(other.attribute("varVal1").unwrap_or_default().to_owned()),
        VarType::Bool => ScalarValue::Bool(!other.attribute("boolVal").unwrap_or("True").eq_ignore_ascii_case("false")),
    };
    Some(TriggerAction::SetVariable { variable_id: id, value, operator })
}

fn open_url(sh: &mut Shared, data: Node) -> Option<TriggerAction> {
    let url = child(data, "other").and_then(|o| attr(o, "open"))?;
    if !url.starts_with("https://") || url.contains(char::is_whitespace) || url.len() > scormcraft_core::limits::MAX_URL {
        let shown: String = url.chars().take(URL_IN_NOTE).collect();
        sh.notes.count(format!("a link to {shown} was skipped (SCORMCraft opens https:// addresses only)"));
        return None;
    }
    Some(TriggerAction::OpenUrl { url: url.to_owned(), target: LinkTarget::Blank })
}

/// `None` when a condition cannot be expressed; the whole trigger is then dropped.
///
/// A condition is "variable [is] value", "variable [is] another variable" or
/// "object is in state". State checks all have to hold, whatever the "and" /
/// "or" in front of them says, so a trigger that mixes them with "or" is dropped.
fn conditions(sh: &mut Shared, sc: &Scope, trig: Node) -> Option<(Vec<Condition>, Vec<StateCondition>)> {
    let Some(list) = child(trig, "condLst") else { return Some((Vec::new(), Vec::new())) };
    let mut out: Vec<Condition> = Vec::new();
    let mut states: Vec<StateCondition> = Vec::new();
    let mut joined_by_or = false;
    for (i, c) in descendants(list, "trigCond").enumerate() {
        joined_by_or |= i > 0 && c.attribute("andOr") == Some("or");
        let operator = match c.attribute("op").unwrap_or("eq") {
            "eq" => ComparisonOperator::Eq,
            "ne" | "neq" | "noteq" => ComparisonOperator::Ne,
            "gt" => ComparisonOperator::Gt,
            "lt" => ComparisonOperator::Lt,
            "gte" | "ge" => ComparisonOperator::Ge,
            "lte" | "le" => ComparisonOperator::Le,
            op => {
                sh.notes.count(format!("triggers with the \"{op}\" condition were skipped"));
                return None;
            }
        };
        if c.attribute("dataType") == Some("state") {
            let check = child(c, "shapeState");
            let target = check.and_then(|s| guid(s, "shapeG")).and_then(|g| sc.shapes.get(g));
            let (Some(check), Some(target)) = (check, target) else {
                sh.notes.count("triggers whose condition checks the state of the player's own buttons or of an object that is not on the slide were skipped");
                return None;
            };
            let negate = matches!(check.attribute("op"), Some("ne" | "neq" | "noteq"));
            let state = state_name(attr(check, "name").unwrap_or("Normal"));
            states.push(StateCondition { target_id: target.id.clone(), state, negate });
            continue;
        }
        let Some((id, kind)) = guid(c, "varG").and_then(|g| sh.vars.get(g)).cloned() else {
            sh.notes.count("triggers whose condition uses one of Storyline's own variables were skipped");
            return None;
        };
        let (value, compare_variable_id) = if c.attribute("dataType") == Some("var") {
            let Some((other, _)) = guid(c, "varG2").and_then(|g| sh.vars.get(g)).cloned() else {
                sh.notes.count("triggers whose condition uses one of Storyline's own variables were skipped");
                return None;
            };
            (ScalarValue::Number(0.0), Some(other))
        } else {
            let value = match kind {
                VarType::Number => ScalarValue::Number(num(c, "floatVal1").unwrap_or(0.0)),
                VarType::Text => ScalarValue::String(c.attribute("strVal1").unwrap_or_default().to_owned()),
                VarType::Bool => ScalarValue::Bool(c.attribute("boolVal").is_some_and(|b| b.eq_ignore_ascii_case("true"))),
            };
            (value, None)
        };
        let logic_operator = (!out.is_empty()).then(|| if c.attribute("andOr") == Some("or") { LogicOperator::Or } else { LogicOperator::And });
        out.push(Condition { variable_id: id, operator, value, logic_operator, compare_variable_id });
    }
    if !states.is_empty() && joined_by_or {
        sh.notes.count("triggers that mix a check on an object's state with \"or\" were skipped");
        return None;
    }
    Some((out, states))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Package;
    use crate::ctx::{Notes, Placed};
    use crate::media::{AssetSink, MediaFiles};
    use roxmltree::Document;
    use std::collections::HashMap;

    const SLIDE_G: &str = "slide-guid";
    const LAYER_G: &str = "layer-guid";
    const SHAPE_G: &str = "shape-guid";
    const VAR_G: &str = "var-guid";

    struct World {
        pkg: Package,
        files: MediaFiles,
    }

    fn world() -> World {
        World { pkg: Package::default(), files: MediaFiles::default() }
    }

    fn shared(w: &World) -> Shared<'_> {
        Shared {
            pkg: &w.pkg,
            files: &w.files,
            media: HashMap::new(),
            assets: AssetSink::default(),
            notes: Notes::default(),
            locale: scormcraft_core::LocaleKey::try_from("en").unwrap(),
            vars: HashMap::from([(VAR_G.to_owned(), (Id::with_prefix("var"), VarType::Number))]),
            slides: HashMap::from([(SLIDE_G.to_owned(), Id::with_prefix("slide"))]),
            backgrounds: HashMap::new(),
            pass_score: None,
            stage: (960.0, 540.0),
            scene_ids: Vec::new(),
            scene_at: 0,
            masters: Vec::new(),
            slide_names: HashMap::new(),
            slide_media: Vec::new(),
            stand_ins: HashMap::new(),
            wanted: HashMap::new(),
            neighbours: HashMap::new(),
            lightbox_slides: Default::default(),
            layout_budget: crate::ctx::MAX_LAYOUT_COPIES,
        layout_bytes: crate::ctx::MAX_LAYOUT_BYTES,
        layout_sizes: Default::default(),
        }
    }

    fn placed(start: f64, dur: f64, until_end: bool, layer: Option<Id>) -> Placed {
        Placed { id: Id::with_prefix("button"), start_ms: start, dur_ms: dur, until_end, layer, len_ms: 0.0, variable: None }
    }

    fn scope<'d>(object: &Placed, layer: &Id) -> Scope<'d> {
        let mut sc = Scope::default();
        sc.shapes.insert(SHAPE_G.into(), object.clone());
        sc.layers.insert(LAYER_G.into(), layer.clone());
        sc.states.insert(object.id.clone(), vec!["down".into()]);
        sc
    }

    fn run(xml: &str, owner: Owner, w: &World) -> (Option<Trigger>, Vec<String>) {
        let object = match &owner {
            Owner::Object(o) => o.clone(),
            _ => placed(0.0, 0.0, true, None),
        };
        run_with(xml, owner, w, &object)
    }

    /// Run a trigger on a slide where `object` is the block with guid `SHAPE_G`.
    fn run_with(xml: &str, owner: Owner, w: &World, object: &Placed) -> (Option<Trigger>, Vec<String>) {
        let wrapped = format!("<trig name=\"t\">{xml}</trig>");
        let doc = Document::parse(&wrapped).unwrap();
        let mut sh = shared(w);
        let layer = Id::with_prefix("layer");
        let sc = scope(object, &layer);
        let pending = Pending { owner, trig: doc.root_element() };
        let t = convert(&mut sh, &sc, &pending).into_iter().next();
        (t, sh.notes.finish())
    }

    fn data(event: &str, action: &str, sub: &str, body: &str) -> String {
        format!("<data enabled=\"true\" event=\"{event}\" action=\"{action}\" actSubType=\"{sub}\" NavigationIntent=\"Unspecified\">{body}</data><condLst/>")
    }

    #[test]
    fn a_click_jumps_to_a_slide_next_or_previous() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let body = format!("<slide jumpG=\"{SLIDE_G}\"/>");
        let (t, notes) = run(&data("OnClick", "jumpToSlide", "spec", &body), Owner::Object(o.clone()), &w);
        let t = t.unwrap();
        assert!(matches!(t.event, TriggerEvent::Click { ref target_id } if *target_id == o.id));
        assert!(matches!(t.actions[0], TriggerAction::GoToSlide { .. }));
        assert!(notes.is_empty());
        let (t, _) = run(&data("OnClick", "jumpToSlide", "prev", "<slide/>"), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::PrevSlide]);
        let (t, _) = run(&data("OnClick", "jumpToSlide", "next", "<slide/>"), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::NextSlide]);
        let (t, notes) = run(&data("OnClick", "jumpToSlide", "spec", "<slide jumpG=\"gone\"/>"), Owner::Object(o), &w);
        assert!(t.is_none() && notes.len() == 1);
    }

    #[test]
    fn layers_show_and_a_group_in_a_layer_hides_its_own() {
        let w = world();
        let layer = Id::with_prefix("layer");
        let o = placed(0.0, 0.0, true, Some(layer.clone()));
        let (t, _) = run(&data("OnClick", "showSubSlide", "spec", &format!("<sldLayer showG=\"{LAYER_G}\"/>")), Owner::Object(o.clone()), &w);
        assert!(matches!(t.unwrap().actions[0], TriggerAction::ShowLayer { .. }));
        let (t, _) = run(&data("OnClick", "hideSubSlide", "me", "<sldLayer/>"), Owner::Object(o), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::HideLayer { layer_id: layer }]);
        let (t, notes) = run(&data("OnClick", "hideSubSlide", "me", "<sldLayer/>"), Owner::Object(placed(0.0, 0.0, true, None)), &w);
        assert!(t.is_none() && notes.is_empty(), "off a layer, hiding this layer does nothing");
    }

    #[test]
    fn state_changes_name_their_targets_or_mean_the_owner() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let named = format!("<shape setStateName=\"Disabled\" setstateop=\"ass\"><stateLst><g>{SHAPE_G}</g><g>other</g></stateLst></shape>");
        let (t, _) = run_with(&data("OnStart", "changeShapeState", "spec", &named), Owner::Slide, &w, &o);
        assert_eq!(t.as_ref().unwrap().event, TriggerEvent::SlideStart);
        assert_eq!(t.unwrap().actions, [TriggerAction::SetState { target_id: o.id.clone(), state: "disabled".into() }]);
        let own = "<shape setStateName=\"Down\" setstateop=\"ass\"><stateLst/></shape>";
        let (t, _) = run(&data("OnEntersSlide", "changeShapeState", "next", own), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::SetState { target_id: o.id.clone(), state: "down".into() }]);
        // `setStateG` names the object, whoever owns the trigger.
        let other = placed(0.0, 0.0, true, None);
        let by_g = format!("<shape setStateG=\"{SHAPE_G}\" setStateName=\"Normal\" setstateop=\"ass\"><stateLst/></shape>");
        let (t, _) = run_with(&data("OnEnd", "changeShapeState", "next", &by_g), Owner::Slide, &w, &other);
        assert_eq!(t.unwrap().actions, [TriggerAction::SetState { target_id: other.id.clone(), state: "normal".into() }]);
        let player = "<shape setStateG=\"not-on-the-slide\" setStateName=\"Disabled\" setstateop=\"ass\"><stateLst/></shape>";
        let (t, notes) = run(&data("OnEnd", "changeShapeState", "next", player), Owner::Slide, &w);
        assert!(t.is_none() && notes.len() == 1, "{notes:?}");
        let missing = "<shape setStateName=\"Glowing\" setstateop=\"ass\"><stateLst/></shape>";
        let (t, notes) = run(&data("OnClick", "changeShapeState", "next", missing), Owner::Object(o), &w);
        assert!(t.is_none() && notes.len() == 1);
    }

    #[test]
    fn variables_are_set_by_type_and_builtins_are_skipped() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let body = format!("<other varG=\"{VAR_G}\" op=\"add\" dblVal=\"2\" useVar=\"false\"/>");
        let (t, _) = run(&data("OnClick", "adjustVar", "next", &body), Owner::Object(o.clone()), &w);
        match &t.unwrap().actions[0] {
            TriggerAction::SetVariable { value, operator, .. } => assert_eq!((value, operator), (&ScalarValue::Number(2.0), &SetOperator::Add)),
            other => panic!("{other:?}"),
        }
        let (t, notes) = run(&data("OnClick", "adjustVar", "next", "<other varG=\"builtin\" op=\"ass\"/>"), Owner::Object(o.clone()), &w);
        assert!(t.is_none() && notes.len() == 1);
        let bad_op = format!("<other varG=\"{VAR_G}\" op=\"pow\"/>");
        assert!(run(&data("OnClick", "adjustVar", "next", &bad_op), Owner::Object(o), &w).0.is_none());
    }

    #[test]
    fn links_open_only_https() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let (t, _) = run(&data("OnClick", "jumpToFileUrl", "next", "<other open=\"https://example.com/a\"/>"), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::OpenUrl { url: "https://example.com/a".into(), target: LinkTarget::Blank }]);
        let (t, notes) = run(&data("OnClick", "jumpToFileUrl", "next", "<other open=\"http://example.com/a\"/>"), Owner::Object(o), &w);
        assert!(t.is_none());
        assert!(notes[0].contains("http://example.com/a"), "{notes:?}");
    }

    #[test]
    fn timeline_events_follow_the_object() {
        let w = world();
        let ev = |owner: Owner, name: &str| {
            let body = format!("<shape setStateName=\"Normal\" setstateop=\"ass\"><stateLst><g>{SHAPE_G}</g></stateLst></shape>");
            let (t, _) = run(&data(name, "changeShapeState", "next", &body), owner, &w);
            t.map(|t| t.event)
        };
        let later = placed(2000.0, 3000.0, false, None);
        assert_eq!(ev(Owner::Object(later.clone()), "OnStart"), Some(TriggerEvent::TimelineReach { cue_point_id: None, time: Some(2000.0), layer_id: None }));
        assert_eq!(ev(Owner::Object(later), "OnEnd"), Some(TriggerEvent::TimelineReach { cue_point_id: None, time: Some(5000.0), layer_id: None }));
        assert_eq!(ev(Owner::Object(placed(0.0, 0.0, true, None)), "OnStart"), Some(TriggerEvent::SlideStart));
        assert_eq!(ev(Owner::Object(placed(1.0, 2.0, true, None)), "OnEnd"), Some(TriggerEvent::TimelineEnd));
        assert_eq!(ev(Owner::Slide, "OnEnd"), Some(TriggerEvent::TimelineEnd));
        assert_eq!(ev(Owner::Slide, "OnNextButtonClick"), Some(TriggerEvent::NextButton));
        assert_eq!(ev(Owner::Slide, "OnPrevButtonClick"), Some(TriggerEvent::PrevButton));
        assert!(matches!(ev(Owner::Slide, "OnClick"), Some(TriggerEvent::Click { .. })), "anywhere on the slide");
        // On a layer, the timeline is the layer's own.
        let layer = Id::with_prefix("layer");
        assert_eq!(ev(Owner::Layer(layer.clone(), 4000.0), "OnStart"), Some(TriggerEvent::LayerStart { layer_id: layer.clone() }));
        assert_eq!(
            ev(Owner::Layer(layer.clone(), 4000.0), "OnEnd"),
            Some(TriggerEvent::TimelineReach { cue_point_id: None, time: Some(4000.0), layer_id: Some(layer.clone()) })
        );
        let in_layer = placed(0.0, 0.0, true, Some(layer.clone()));
        assert_eq!(ev(Owner::Object(in_layer), "OnStart"), Some(TriggerEvent::LayerStart { layer_id: layer.clone() }));
        let later_in_layer = placed(1500.0, 500.0, false, Some(layer.clone()));
        assert_eq!(
            ev(Owner::Object(later_in_layer), "OnStart"),
            Some(TriggerEvent::TimelineReach { cue_point_id: None, time: Some(1500.0), layer_id: Some(layer) })
        );
    }

    #[test]
    fn conditions_compare_a_variable_to_a_value() {
        let w = world();
        let ok = format!(
            "<data event=\"OnStart\" action=\"SubmitQuizSL\"/><condLst>\
             <trigCond op=\"gte\" dataType=\"num\" floatVal1=\"3\" varG=\"{VAR_G}\" varG2=\"00000000-0000-0000-0000-000000000000\" andOr=\"and\"><shapeState shapeG=\"00000000-0000-0000-0000-000000000000\"/></trigCond>\
             <trigCond op=\"lt\" dataType=\"num\" floatVal1=\"9\" varG=\"{VAR_G}\" andOr=\"or\"/></condLst>"
        );
        let (t, _) = run(&ok, Owner::Slide, &w);
        let t = t.unwrap();
        assert_eq!(t.actions, [TriggerAction::SubmitResults]);
        assert_eq!(t.conditions.len(), 2);
        assert_eq!((t.conditions[0].operator, t.conditions[0].logic_operator), (ComparisonOperator::Ge, None));
        assert_eq!((t.conditions[1].operator, t.conditions[1].logic_operator), (ComparisonOperator::Lt, Some(LogicOperator::Or)));

        let two_vars = format!("<data event=\"OnStart\" action=\"SubmitQuizSL\"/><condLst><trigCond op=\"gte\" dataType=\"var\" varG=\"{VAR_G}\" varG2=\"{VAR_G}\"/></condLst>");
        let (t, _) = run(&two_vars, Owner::Slide, &w);
        let compared = t.unwrap().conditions.remove(0);
        assert_eq!((compared.operator, compared.compare_variable_id.is_some()), (ComparisonOperator::Ge, true));
        let own = format!("<data event=\"OnStart\" action=\"SubmitQuizSL\"/><condLst><trigCond op=\"gte\" dataType=\"var\" varG=\"{VAR_G}\" varG2=\"builtin\"/></condLst>");
        let (t, notes) = run(&own, Owner::Slide, &w);
        assert!(t.is_none() && notes.len() == 1);
    }

    #[test]
    fn lightboxes_restarts_hovers_and_state_checks_come_over() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let body = format!("<slide lightBoxG=\"{SLIDE_G}\"/>");
        let (t, notes) = run(&data("OnClick", "LightboxSlide", "spec", &body), Owner::Object(o.clone()), &w);
        assert!(matches!(t.unwrap().actions[0], TriggerAction::OpenLightbox { .. }));
        assert!(notes.is_empty());
        let (t, _) = run(&data("OnClick", "LightboxSlide", "spec", "<slide lightBoxG=\"gone\"/>"), Owner::Object(o.clone()), &w);
        assert!(t.is_none());
        let (t, _) = run(&data("OnClick", "restartProject", "spec", ""), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::RestartCourse]);
        let (t, _) = run(&data("OnMouseHover", "exitProject", "spec", ""), Owner::Object(o.clone()), &w);
        assert!(matches!(t.unwrap().event, TriggerEvent::Hover { .. }));
        let minus = format!("<other varG=\"{VAR_G}\" op=\"minus\" dblVal=\"2\" useVar=\"false\"/>");
        let (t, _) = run(&data("OnClick", "adjustVar", "next", &minus), Owner::Object(o.clone()), &w);
        assert!(matches!(t.unwrap().actions[0], TriggerAction::SetVariable { operator: SetOperator::Subtract, .. }));

        let state = format!(
            "<data event=\"OnClick\" action=\"exitProject\"/><condLst><trigCond dataType=\"state\" op=\"noteq\">\
             <shapeState shapeG=\"{SHAPE_G}\" op=\"noteq\" name=\"Down\"/></trigCond></condLst>"
        );
        let (t, _) = run(&state, Owner::Object(o.clone()), &w);
        let t = t.unwrap();
        assert!(t.conditions.is_empty());
        assert_eq!((t.state_conditions.len(), t.state_conditions[0].negate), (1, true));
    }

    #[test]
    fn what_scormcraft_cannot_do_is_counted() {
        let w = world();
        let o = placed(0.0, 0.0, true, None);
        let (t, notes) = run(&data("OnClick", "teleport", "spec", ""), Owner::Object(o.clone()), &w);
        assert!(t.is_none() && notes.len() == 1);
        let (t, _) = run(&data("OnClick", "exitProject", "spec", ""), Owner::Object(o.clone()), &w);
        assert_eq!(t.unwrap().actions, [TriggerAction::ExitCourse]);
    }
}
