//! Cue points on the timeline (the slide's, or the layer being edited's): named moments that triggers can react to,
//! and that can pause the slide until the learner continues.
//!
//! Click empty space in the cue row to add one, drag a cue to move it, and
//! click it to rename it, make it pause, or delete it. From the keyboard,
//! "Add cue point" puts one at the playhead, Tab reaches each cue, Enter
//! opens it and the left and right arrows move it.

use dioxus::prelude::*;
use scormcraft_core::schema::{CuePoint, Timeline};
use scormcraft_core::Id;

use super::layers::patch_scope;
use super::ui::Ui;
use super::Doc;
use crate::i18n::tr;
use crate::trf;

/// Cue times snap to tenths of a second.
const SNAP_MS: f64 = 100.0;

fn snap(ms: f64) -> f64 {
    ((ms / SNAP_MS).round() * SNAP_MS).max(0.0)
}

/// The label cell beside the cue row, in the names column, with the
/// keyboard's way to add a cue: at the playhead.
#[component]
pub fn CueLabel(count: usize, visible_ms: f64) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    rsx! {
        div { class: "timeline-cue-label", title: tr("Click the row to add a cue point"),
            span { {tr("Cue points")} }
            button {
                r#type: "button",
                class: "timeline-toggle",
                title: tr("Add a cue point at the playhead"),
                "aria-label": tr("Add a cue point at the playhead"),
                onclick: move |_| {
                    let at = snap(ui.playhead.peek().unwrap_or(0.0)).min(visible_ms);
                    let cue = CuePoint { id: Id::new(), time: at, pause_timeline: false, wait_for_click: false, label: Some(format!("Cue {}", count + 1)) };
                    patch_scope(doc, "cue.add", move |scope| scope.timeline.get_or_insert_with(Timeline::default).cue_points.push(cue));
                    doc.seal();
                },
                "+"
            }
        }
    }
}

/// A cue being dragged: which, where the pointer started, and its time then.
#[derive(Clone, PartialEq)]
struct Grab {
    id: Id,
    start_x: f64,
    start_ms: f64,
}

#[component]
pub fn CueRow(cues: Vec<CuePoint>, pps: f64, visible_ms: f64) -> Element {
    let doc = use_context::<Doc>();
    let mut open = use_signal(|| None::<Id>);
    let mut grab = use_signal(|| None::<Grab>);
    let shown = open().and_then(|id| cues.iter().find(|c| c.id == id).cloned());
    let count = cues.len();

    let add = move |e: PointerEvent| {
        let at = snap(e.element_coordinates().x / pps * 1000.0).min(visible_ms);
        let cue = CuePoint { id: Id::new(), time: at, pause_timeline: false, wait_for_click: false, label: Some(format!("Cue {}", count + 1)) };
        let id = cue.id.clone();
        patch_scope(doc, "cue.add", move |scope| scope.timeline.get_or_insert_with(Timeline::default).cue_points.push(cue));
        doc.seal();
        open.set(Some(id));
    };
    let on_move = move |e: PointerEvent| {
        let Some(g) = grab.peek().clone() else { return };
        let to = snap(g.start_ms + (e.client_coordinates().x - g.start_x) / pps * 1000.0);
        update(doc, &g.id, "time", move |c| c.time = to);
    };
    let mut release = move || {
        if grab.peek().is_some() {
            grab.set(None);
            doc.seal();
        }
    };

    rsx! {
        div {
            class: "timeline-cues",
            onpointerdown: add,
            onpointermove: on_move,
            onpointerup: move |_| release(),
            onpointerleave: move |_| release(),
            for cue in cues {
                Marker {
                    key: "{cue.id}",
                    cue: cue.clone(),
                    left: cue.time / 1000.0 * pps,
                    active: open() == Some(cue.id.clone()),
                    on_open: move |id: Id| open.set(Some(id)),
                    on_grab: move |(id, x, ms): (Id, f64, f64)| {
                        open.set(Some(id.clone()));
                        grab.set(Some(Grab { id, start_x: x, start_ms: ms }));
                    },
                }
            }
            if let Some(cue) = shown {
                CueCard { key: "{cue.id}", cue: cue.clone(), left: cue.time / 1000.0 * pps, on_close: move |_| open.set(None) }
            }
        }
    }
}

#[component]
fn Marker(cue: CuePoint, left: f64, active: bool, on_open: EventHandler<Id>, on_grab: EventHandler<(Id, f64, f64)>) -> Element {
    let doc = use_context::<Doc>();
    let label = cue.label.clone().unwrap_or_else(|| tr("Cue").into());
    let (id, time) = (cue.id.clone(), cue.time);
    let (open_id, key_id) = (id.clone(), id.clone());
    let class = match (active, cue.pause_timeline) {
        (true, _) => "timeline-cue active",
        (_, true) => "timeline-cue pause",
        _ => "timeline-cue",
    };
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            style: "left:{left}px;",
            "aria-label": trf!("Cue point {label} at {seconds} seconds. Enter to edit, left and right arrows to move.", label = label, seconds = format!("{:.1}", time / 1000.0)),
            onclick: move |e| {
                e.stop_propagation();
                on_open.call(open_id.clone());
            },
            onkeydown: move |e| {
                let sign = match e.key() {
                    Key::ArrowLeft => -1.0,
                    Key::ArrowRight => 1.0,
                    _ => return,
                };
                e.prevent_default();
                e.stop_propagation();
                let step = if e.modifiers().shift() { 1000.0 } else { SNAP_MS };
                let to = snap(time + sign * step);
                update(doc, &key_id, "time", move |c| c.time = to);
            },
            onblur: move |_| doc.seal(),
            title: if cue.pause_timeline { trf!("{label} at {seconds}s, pauses", label = label, seconds = format!("{:.1}", time / 1000.0)) } else { trf!("{label} at {seconds}s", label = label, seconds = format!("{:.1}", time / 1000.0)) },
            onpointerdown: move |e| {
                e.stop_propagation();
                on_grab.call((id.clone(), e.client_coordinates().x, time));
            },
            span { "{label}" }
        }
    }
}

/// Rename, pause or delete the open cue.
#[component]
fn CueCard(cue: CuePoint, left: f64, on_close: EventHandler<()>) -> Element {
    let doc = use_context::<Doc>();
    let ids = use_hook(|| CopyValue::new(cue.id.clone()));
    let label = cue.label.clone().unwrap_or_default();
    rsx! {
        div { class: "cue-card", style: "left:{left}px;", onpointerdown: move |e| e.stop_propagation(),
            input {
                class: "cue-card-name",
                "aria-label": tr("Cue name"),
                value: "{label}",
                maxlength: "100",
                oninput: move |e| {
                    let v = e.value();
                    update(doc, &ids.cloned(), "label", move |c| c.label = (!v.trim().is_empty()).then_some(v));
                },
                onblur: move |_| doc.seal(),
                onkeydown: move |e| {
                    e.stop_propagation();
                    if e.key() == Key::Enter || e.key() == Key::Escape {
                        doc.seal();
                        on_close.call(());
                    }
                },
            }
            label { class: "studio-check",
                input { r#type: "checkbox", checked: cue.pause_timeline,
                    onchange: move |e: FormEvent| {
                        let on = e.checked();
                        // Unticking the pause also drops the click that would end it.
                        update(doc, &ids.cloned(), "pause", move |c| {
                            c.pause_timeline = on;
                            c.wait_for_click &= on;
                        });
                        doc.seal();
                    } }
                {tr("Pause here until the learner continues")}
            }
            // Only means something for a pause, so it only shows with one.
            if cue.pause_timeline || cue.wait_for_click {
                label { class: "studio-check",
                    input { r#type: "checkbox", checked: cue.wait_for_click,
                        onchange: move |e: FormEvent| {
                            let on = e.checked();
                            update(doc, &ids.cloned(), "wait", move |c| c.wait_for_click = on);
                            doc.seal();
                        } }
                    {tr("A click on the slide or Next continues")}
                }
            }
            div { class: "cue-card-actions",
                button { r#type: "button", class: "studio-button ghost small",
                    onclick: move |_| {
                        let id = ids.cloned();
                        patch_scope(doc, "cue.remove", move |scope| if let Some(t) = scope.timeline { t.cue_points.retain(|c| c.id != id) });
                        doc.seal();
                        on_close.call(());
                    },
                    {tr("Delete")}
                }
                button { r#type: "button", class: "studio-button small", onclick: move |_| { doc.seal(); on_close.call(()); }, {tr("Done")} }
            }
        }
    }
}

/// Change cue `id` in the timeline being edited; `field` names the undo step.
fn update(doc: Doc, id: &Id, field: &str, f: impl FnOnce(&mut CuePoint)) {
    patch_scope(doc, &format!("cue{id}.{field}"), |scope| {
        if let Some(c) = scope.timeline.as_mut().and_then(|t| t.cue_points.iter_mut().find(|c| &c.id == id)) {
            f(c);
        }
    });
}
