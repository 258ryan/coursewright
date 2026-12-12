//! The fields for one action in the trigger editor: which kind it is, and
//! whatever that kind needs (a slide, a layer, a variable and a value, a web
//! address, …). Each kind's fields are a small function of the action, the
//! slide's contents and a callback that stores the changed action.

use dioxus::prelude::*;
use scormcraft_core::schema::{
    FeedbackStyle, LinkTarget, LocalizedString, NavDirection, ScalarValue, SetOperator, Trigger, TriggerAction,
    BUILTIN_STATES,
};
use scormcraft_core::{Id, MediaSrc};

use super::kinds::{operators_for, ActionKind, ACTION_GROUPS};
use super::lookup::Lookup;
use super::pick::{
    block_options, coerce, id_value, layer_options, media_options, parse_id, path_options, scene_options, slide_options, variable_options,
    Opt, Select, ValueField,
};
use crate::editor::inspector::AssetPicker;
use crate::editor::Doc;
use crate::i18n::tr;

/// One action of the trigger being edited: the kind picker and its fields.
#[component]
pub fn ActionFields(trigger: Signal<Trigger>, index: usize, slide: Id, selected: Option<Id>) -> Element {
    let doc = use_context::<Doc>();
    let set = use_callback(move |a: TriggerAction| {
        if let Some(slot) = trigger.write().actions.get_mut(index) {
            *slot = a;
        }
    });
    let course = doc.course.read().clone();
    let (Some(action), Some(current)) = (trigger.read().actions.get(index).cloned(), course.find_slide(&slide)) else {
        return rsx! {};
    };
    let l = Lookup::new(&course, current);
    let kind = ActionKind::of(&action);
    let kinds: Vec<Opt> = ACTION_GROUPS
        .iter()
        .flat_map(|(g, ks)| ks.iter().map(move |k| Opt::new(k.info().0, tr(k.info().1)).in_group(tr(g))))
        .collect();
    let starting = {
        let (course, slide_id) = (course.clone(), slide.clone());
        move |k: ActionKind| {
            let l = Lookup::new(&course, course.find_slide(&slide_id).expect("slide exists while editing"));
            k.starting(&l, selected.as_ref())
        }
    };
    rsx! {
        Select {
            label: tr("Action"),
            value: kind.info().0,
            options: kinds,
            wide: true,
            on_change: move |key: String| {
                if let Some(k) = ActionKind::from_key(&key) {
                    if k != kind {
                        set.call(starting(k));
                    }
                }
            },
        }
        {kind_fields(&action, &l, set)}
    }
}

/// The fields specific to this kind of action.
fn kind_fields(action: &TriggerAction, l: &Lookup, set: Callback<TriggerAction>) -> Element {
    match action {
        TriggerAction::GoToSlide { slide_id } => rsx! {
            Select { label: tr("Slide"), wide: true, value: id_value(slide_id), options: slide_options(l),
                on_change: move |v: String| if let Some(id) = parse_id(&v) { set.call(TriggerAction::GoToSlide { slide_id: id }) } }
        },
        TriggerAction::OpenLightbox { slide_id } => rsx! {
            Select { label: tr("Slide"), wide: true, value: id_value(slide_id), options: slide_options(l),
                on_change: move |v: String| if let Some(id) = parse_id(&v) { set.call(TriggerAction::OpenLightbox { slide_id: id }) } }
        },
        TriggerAction::GoToScene { scene_id } => rsx! {
            Select { label: tr("Scene"), wide: true, value: id_value(scene_id), options: scene_options(l),
                on_change: move |v: String| if let Some(id) = parse_id(&v) { set.call(TriggerAction::GoToScene { scene_id: id }) } }
        },
        TriggerAction::ShowLayer { layer_id } => layer_select(l, layer_id, move |id| set.call(TriggerAction::ShowLayer { layer_id: id })),
        TriggerAction::HideLayer { layer_id } => layer_select(l, layer_id, move |id| set.call(TriggerAction::HideLayer { layer_id: id })),
        TriggerAction::ToggleLayer { layer_id } => layer_select(l, layer_id, move |id| set.call(TriggerAction::ToggleLayer { layer_id: id })),
        TriggerAction::PlayMedia { object_id } => media_select(l, object_id, move |id| set.call(TriggerAction::PlayMedia { object_id: id })),
        TriggerAction::PauseMedia { object_id } => media_select(l, object_id, move |id| set.call(TriggerAction::PauseMedia { object_id: id })),
        TriggerAction::StopMedia { object_id } => media_select(l, object_id, move |id| set.call(TriggerAction::StopMedia { object_id: id })),
        TriggerAction::PlayAudio { src } => audio_fields(src, set),
        TriggerAction::SetVariable { variable_id, value, operator } => variable_fields(variable_id, value, *operator, l, set),
        TriggerAction::OpenUrl { url, target } => url_fields(url, *target, set),
        TriggerAction::ShowFeedback { message, style } => feedback_fields(message, *style, l, set),
        TriggerAction::AddClass { target_id, class_name } => class_fields(target_id, class_name, l, set),
        TriggerAction::SetState { target_id, state } => state_fields(target_id, state, l, set),
        TriggerAction::MoveAlongPath { path_id } => path_select(l, path_id, move |id| set.call(TriggerAction::MoveAlongPath { path_id: id })),
        TriggerAction::LockNavigation { direction } => {
            direction_select(*direction, move |d| set.call(TriggerAction::LockNavigation { direction: d }))
        }
        TriggerAction::UnlockNavigation { direction } => {
            direction_select(*direction, move |d| set.call(TriggerAction::UnlockNavigation { direction: d }))
        }
        TriggerAction::NextSlide
        | TriggerAction::PrevSlide
        | TriggerAction::SubmitResults
        | TriggerAction::PauseTimeline
        | TriggerAction::ResumeTimeline
        | TriggerAction::RestartTimeline
        | TriggerAction::RestartCourse
        | TriggerAction::ReviewQuiz
        | TriggerAction::ExitCourse => rsx! {},
    }
}

fn path_select(l: &Lookup, path: &Id, on_pick: impl Fn(Id) + 'static) -> Element {
    let options = path_options(l);
    rsx! {
        if options.is_empty() {
            p { class: "studio-muted", {tr("No object on this slide has a motion path yet. Add one in the Animations pane.")} }
        }
        Select { label: tr("Motion path"), wide: true, value: id_value(path), options,
            on_change: move |v: String| if let Some(id) = parse_id(&v) { on_pick(id) } }
    }
}

fn layer_select(l: &Lookup, layer: &Id, on_pick: impl Fn(Id) + 'static) -> Element {
    let options = layer_options(l);
    rsx! {
        if options.is_empty() {
            p { class: "studio-muted", {tr("This slide has no layers yet. Add one in the Layers pane.")} }
        }
        Select { label: tr("Layer"), wide: true, value: id_value(layer), options,
            on_change: move |v: String| if let Some(id) = parse_id(&v) { on_pick(id) } }
    }
}

fn media_select(l: &Lookup, object: &Id, on_pick: impl Fn(Id) + 'static) -> Element {
    let options = media_options(l);
    rsx! {
        if options.is_empty() {
            p { class: "studio-muted", {tr("There is no video or audio on this slide.")} }
        }
        Select { label: tr("Media"), wide: true, value: id_value(object), options,
            on_change: move |v: String| if let Some(id) = parse_id(&v) { on_pick(id) } }
    }
}

fn direction_select(current: NavDirection, on_pick: impl Fn(NavDirection) + 'static) -> Element {
    let value = match current {
        NavDirection::Next => "next",
        NavDirection::Prev => "prev",
        NavDirection::Both => "both",
    };
    rsx! {
        Select {
            label: tr("Direction"),
            wide: true,
            value,
            options: vec![Opt::new("next", tr("Forward (Next)")), Opt::new("prev", tr("Backward (Previous)")), Opt::new("both", tr("Both"))],
            on_change: move |v: String| on_pick(match v.as_str() {
                "prev" => NavDirection::Prev,
                "both" => NavDirection::Both,
                _ => NavDirection::Next,
            }),
        }
    }
}

fn audio_fields(src: &MediaSrc, set: Callback<TriggerAction>) -> Element {
    rsx! {
        AssetPicker { value: src.as_str().to_owned(), accept: "audio/*", on_pick: move |s: MediaSrc| set.call(TriggerAction::PlayAudio { src: s }) }
    }
}

fn operator_label(op: SetOperator, kind: scormcraft_core::schema::VariableType) -> &'static str {
    use scormcraft_core::schema::VariableType::String as Text;
    match op {
        SetOperator::Set => tr("Set to"),
        SetOperator::Add if kind == Text => tr("Append"),
        SetOperator::Add => tr("Add"),
        SetOperator::Subtract => tr("Subtract"),
        SetOperator::Multiply => tr("Multiply by"),
        SetOperator::Divide => tr("Divide by"),
        SetOperator::Toggle => tr("Toggle"),
    }
}

fn operator_key(op: SetOperator) -> &'static str {
    match op {
        SetOperator::Set => "set",
        SetOperator::Add => "add",
        SetOperator::Subtract => "subtract",
        SetOperator::Multiply => "multiply",
        SetOperator::Divide => "divide",
        SetOperator::Toggle => "toggle",
    }
}

fn variable_fields(variable_id: &Id, value: &ScalarValue, operator: SetOperator, l: &Lookup, set: Callback<TriggerAction>) -> Element {
    let variables = l.course.variables.clone();
    let kind = l.variable(variable_id).map(|v| v.kind);
    let options = variable_options(l);
    let (current_value, current_op) = (value.clone(), operator);
    let ops: Vec<Opt> = kind.map(|k| operators_for(k).iter().map(|o| Opt::new(operator_key(*o), operator_label(*o, k))).collect()).unwrap_or_default();
    rsx! {
        if options.is_empty() {
            p { class: "studio-muted", {tr("There are no variables yet. Add one with Variables.")} }
        }
        Select {
            label: tr("Variable"),
            wide: true,
            value: id_value(variable_id),
            options,
            on_change: {
                let (value, operator) = (current_value.clone(), current_op);
                move |v: String| {
                    let Some(var) = parse_id(&v).and_then(|id| variables.iter().find(|x| x.id == id)) else { return };
                    let operator = if operators_for(var.kind).contains(&operator) { operator } else { SetOperator::Set };
                    set.call(TriggerAction::SetVariable { variable_id: var.id.clone(), value: coerce(&value, var.kind), operator });
                }
            },
        }
        if let Some(kind) = kind {
            Select {
                label: tr("Operation"),
                value: operator_key(operator),
                options: ops,
                on_change: {
                    let (variable_id, value) = (variable_id.clone(), value.clone());
                    move |v: String| {
                        let op = operators_for(kind).iter().copied().find(|o| operator_key(*o) == v).unwrap_or(SetOperator::Set);
                        set.call(TriggerAction::SetVariable { variable_id: variable_id.clone(), value: value.clone(), operator: op });
                    }
                },
            }
            if operator != SetOperator::Toggle {
                ValueField {
                    label: tr("Value"),
                    kind,
                    value: value.clone(),
                    on_change: {
                        let variable_id = variable_id.clone();
                        move |v: ScalarValue| set.call(TriggerAction::SetVariable { variable_id: variable_id.clone(), value: v, operator })
                    },
                }
            }
        }
    }
}

fn url_fields(url: &str, target: LinkTarget, set: Callback<TriggerAction>) -> Element {
    let url_now = url.to_owned();
    let tab = if target == LinkTarget::Current { "self" } else { "blank" };
    rsx! {
        label { class: "studio-field wide",
            span { {tr("Web address")} }
            input {
                r#type: "url",
                placeholder: "https://",
                value: "{url}",
                oninput: move |e| set.call(TriggerAction::OpenUrl { url: e.value(), target }),
                onkeydown: move |e| e.stop_propagation(),
            }
        }
        Select {
            label: tr("Open in"),
            wide: true,
            value: tab,
            options: vec![Opt::new("blank", tr("A new tab")), Opt::new("self", tr("This tab"))],
            on_change: move |v: String| {
                let target = if v == "self" { LinkTarget::Current } else { LinkTarget::Blank };
                set.call(TriggerAction::OpenUrl { url: url_now.clone(), target });
            },
        }
    }
}

fn feedback_fields(message: &LocalizedString, style: FeedbackStyle, l: &Lookup, set: Callback<TriggerAction>) -> Element {
    let language = l.course.metadata.language.clone();
    let text = message.get(language.as_str()).or_else(|| message.0.values().next().map(String::as_str)).unwrap_or("").to_owned();
    let style_key = match style {
        FeedbackStyle::Success => "success",
        FeedbackStyle::Error => "error",
        FeedbackStyle::Info => "info",
    };
    let (for_text, for_style) = (message.clone(), message.clone());
    rsx! {
        label { class: "studio-field wide",
            span { {tr("Message")} }
            textarea {
                rows: "2",
                value: "{text}",
                oninput: move |e| {
                    let mut m = for_text.clone();
                    m.0.insert(language.clone(), e.value());
                    set.call(TriggerAction::ShowFeedback { message: m, style });
                },
                onkeydown: move |e| e.stop_propagation(),
            }
        }
        Select {
            label: tr("Look"),
            wide: true,
            value: style_key,
            options: vec![Opt::new("info", tr("Information")), Opt::new("success", tr("Success")), Opt::new("error", tr("Error"))],
            on_change: move |v: String| {
                let style = match v.as_str() {
                    "success" => FeedbackStyle::Success,
                    "error" => FeedbackStyle::Error,
                    _ => FeedbackStyle::Info,
                };
                set.call(TriggerAction::ShowFeedback { message: for_style.clone(), style });
            },
        }
    }
}

fn class_fields(target: &Id, class_name: &str, l: &Lookup, set: Callback<TriggerAction>) -> Element {
    let class_now = class_name.to_owned();
    let target_now = target.clone();
    rsx! {
        Select { label: tr("Object"), wide: true, value: id_value(target), options: block_options(l),
            on_change: move |v: String| if let Some(id) = parse_id(&v) {
                set.call(TriggerAction::AddClass { target_id: id, class_name: class_now.clone() })
            } }
        label { class: "studio-field wide",
            span { {tr("Class name")} }
            input {
                r#type: "text",
                value: "{class_name}",
                oninput: move |e| set.call(TriggerAction::AddClass { target_id: target_now.clone(), class_name: e.value() }),
                onkeydown: move |e| e.stop_propagation(),
            }
        }
    }
}

/// States a block can be switched to: the built-in ones and its own.
pub fn state_options(l: &Lookup, block: &Id) -> Vec<Opt> {
    let mut names: Vec<String> = BUILTIN_STATES.iter().map(|s| (*s).to_owned()).collect();
    if let Some(b) = l.block(block) {
        for s in &b.base.states {
            if !names.contains(&s.name) {
                names.push(s.name.clone());
            }
        }
    }
    names.into_iter().map(|n| Opt::new(&n, n.clone())).collect()
}

fn state_fields(target: &Id, state: &str, l: &Lookup, set: Callback<TriggerAction>) -> Element {
    let state_now = state.to_owned();
    let target_now = target.clone();
    rsx! {
        Select { label: tr("Object"), wide: true, value: id_value(target), options: block_options(l),
            on_change: move |v: String| if let Some(id) = parse_id(&v) {
                set.call(TriggerAction::SetState { target_id: id, state: state_now.clone() })
            } }
        Select { label: tr("State"), wide: true, value: state.to_owned(), options: state_options(l, target),
            on_change: move |v: String| set.call(TriggerAction::SetState { target_id: target_now.clone(), state: v }) }
    }
}
