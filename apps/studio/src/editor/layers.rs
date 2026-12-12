//! Layers: the panel that lists a slide's base layer and its layers, the
//! layer edits behind it, and the Layer Properties dialog.
//!
//! Choosing a layer makes the canvas edit that layer: blocks are inserted,
//! selected and moved inside it, and the base layer shows dimmed underneath
//! (or not at all, if the layer hides base objects, as at runtime). The
//! eye on each row decides which other layers are painted while authoring;
//! it is a view setting and is not saved with the course.
//!
//! The layer being edited is [`Doc::active_layer`]. Anything that follows
//! the slide being edited (the timeline, for one) should follow it too: a
//! layer has its own `timeline` and its own blocks.

use std::collections::{BTreeSet, HashSet};

use dioxus::prelude::*;
use scormcraft_core::schema::{
    Anchor, Block, LayerRevisit, Slide, SlideLayer, Timeline,
};
use scormcraft_core::Id;
use scormcraft_edit::{slide_with_fresh_ids, Parent};
use scormcraft_player::Player;

use super::actions;
use super::dialog::{Choice, Dialog, Number, Section, Text, Toggle};
use super::icons::Icon;
use super::thumbnails::RenameField;
use super::ui::Ui;
use super::Doc;
use crate::i18n::{mark, tr};
use crate::trf;

// ---------------------------------------------------------------------------
// What the canvas edits
// ---------------------------------------------------------------------------

impl Doc {
    /// The layer being edited, or `None` for the base layer. A layer that
    /// isn't on the current slide (or no longer exists) doesn't count, so
    /// switching slides or undoing a deleted layer falls back to the base.
    pub fn active_layer(&self) -> Option<Id> {
        let id = self.layer.read().clone()?;
        let course = self.course.read();
        let slide = course.find_slide(&self.slide.read())?;
        slide.base.layers.iter().any(|l| l.id == id).then_some(id)
    }

    /// Edit `layer` (or the base layer, with `None`), dropping the selection.
    pub fn edit_layer(mut self, layer: Option<Id>) {
        self.layer.set(layer);
        self.selection.set(Vec::new());
    }
}

pub fn parent_of(slide: &Id, layer: Option<&Id>) -> Parent {
    match layer {
        Some(l) => Parent::Layer(l.clone()),
        None => Parent::Slide(slide.clone()),
    }
}

/// The top-level blocks of the layer being edited.
pub fn edit_blocks<'a>(slide: &'a Slide, layer: Option<&Id>) -> &'a [Block] {
    layer
        .and_then(|id| slide.base.layers.iter().find(|l| &l.id == id))
        .map(|l| l.blocks.as_slice())
        .unwrap_or(&slide.base.blocks)
}

/// The timeline of the base layer, or of `layer` when it is being edited.
/// Panes that show or edit the timeline read it through here.
pub fn edit_timeline<'a>(slide: &'a Slide, layer: Option<&Id>) -> Option<&'a Timeline> {
    match layer.and_then(|id| slide.base.layers.iter().find(|l| &l.id == id)) {
        Some(l) => l.timeline.as_ref(),
        None => slide.base.timeline.as_ref(),
    }
}

/// How long the edited layer's timeline runs, in ms: the base slide's, or
/// the layer's own.
pub fn edit_length(slide: &Slide, layer: Option<&Id>) -> f64 {
    match layer.and_then(|id| slide.base.layers.iter().find(|l| &l.id == id)) {
        Some(l) => Player::layer_length(l),
        None => Player::timeline_length(slide),
    }
}

/// The blocks and timeline being edited, mutably (see [`scope_mut`]).
pub struct ScopeMut<'a> {
    pub blocks: &'a mut Vec<Block>,
    pub timeline: &'a mut Option<Timeline>,
}

/// The blocks and timeline of the base layer, or of `layer` when it is
/// being edited, so one edit works on either.
pub fn scope_mut<'a>(slide: &'a mut Slide, layer: Option<&Id>) -> ScopeMut<'a> {
    let base = &mut slide.base;
    match layer.and_then(|id| base.layers.iter().position(|l| &l.id == id)) {
        Some(i) => {
            let l = &mut base.layers[i];
            ScopeMut { blocks: &mut l.blocks, timeline: &mut l.timeline }
        }
        None => ScopeMut { blocks: &mut base.blocks, timeline: &mut base.timeline },
    }
}

/// [`actions::patch_slide`] for the blocks and timeline being edited. The
/// layer is part of the undo key, so edits in different layers never merge.
pub fn patch_scope(doc: Doc, field: &str, f: impl FnOnce(ScopeMut)) {
    let layer = doc.active_layer();
    let key = match &layer {
        Some(l) => format!("{field}@{l}"),
        None => field.to_owned(),
    };
    actions::patch_slide(doc, &key, |s| f(scope_mut(s, layer.as_ref())));
}

/// The layers to paint on the canvas, in stacking order: the one being
/// edited and any others whose eye is on.
pub fn shown_layers(slide: &Slide, active: Option<&Id>, eyes: &BTreeSet<Id>) -> Vec<Id> {
    slide.base.layers.iter().filter(|l| Some(&l.id) == active || eyes.contains(&l.id)).map(|l| l.id.clone()).collect()
}

// ---------------------------------------------------------------------------
// Layer edits
// ---------------------------------------------------------------------------

/// A new empty layer named so as not to repeat one on the slide.
pub fn new_layer(slide: &Slide) -> SlideLayer {
    let taken: HashSet<&str> = slide.base.layers.iter().map(|l| l.name.as_str()).collect();
    let name = (slide.base.layers.len() + 1..)
        .map(|n| format!("Layer {n}"))
        .find(|n| !taken.contains(n.as_str()))
        .unwrap_or_else(|| "Layer".into());
    SlideLayer {
        id: Id::with_prefix("layer"),
        name,
        blocks: Vec::new(),
        visible: false,
        is_dialog: false,
        prevent_base_interaction: false,
        hide_base_objects: false,
        hide_other_layers: false,
        hide_on_timeline_end: false,
        pause_base_timeline: false,
        revisit_behavior: LayerRevisit::Reset,
        width_pct: None,
        height_pct: None,
        anchor: None,
        timeline: None,
    }
}

/// Swap a layer with its neighbour in the stacking order; `up` moves it
/// towards the top. Returns whether anything moved.
pub fn move_layer(slide: &mut Slide, id: &Id, up: bool) -> bool {
    let Some(i) = slide.base.layers.iter().position(|l| &l.id == id) else { return false };
    let j = if up { i + 1 } else { i.wrapping_sub(1) };
    if j >= slide.base.layers.len() {
        return false;
    }
    slide.base.layers.swap(i, j);
    true
}

/// A copy of layer `id`, with fresh ids for it and its blocks.
fn copy_of(slide: &Slide, id: &Id) -> Option<SlideLayer> {
    let i = slide.base.layers.iter().position(|l| &l.id == id)?;
    let mut copy = slide_with_fresh_ids(slide).base.layers.into_iter().nth(i)?;
    copy.name = format!("{} copy", slide.base.layers[i].name);
    Some(copy)
}

fn patch_layer(doc: Doc, id: &Id, field: &str, f: impl FnOnce(&mut SlideLayer)) {
    actions::patch_slide(doc, &format!("layer:{id}:{field}"), |s| {
        if let Some(l) = s.base.layers.iter_mut().find(|l| &l.id == id) {
            f(l)
        }
    });
}

pub fn add_layer(doc: Doc) {
    let Some(slide) = doc.current_slide() else { return };
    let layer = new_layer(&slide);
    let id = layer.id.clone();
    actions::patch_slide(doc, "layers", |s| s.base.layers.push(layer));
    doc.seal();
    doc.edit_layer(Some(id));
}

fn duplicate_layer(doc: Doc, id: &Id) {
    let Some(slide) = doc.current_slide() else { return };
    let Some(copy) = copy_of(&slide, id) else { return };
    let new_id = copy.id.clone();
    actions::patch_slide(doc, "layers", |s| {
        let at = s.base.layers.iter().position(|l| &l.id == id).map(|i| i + 1).unwrap_or(s.base.layers.len());
        s.base.layers.insert(at, copy);
    });
    doc.seal();
    doc.edit_layer(Some(new_id));
}

/// Delete a layer together with everything that points into it (triggers,
/// timeline entries, hotspot actions), as one undo step.
fn delete_layer(doc: Doc, mut ui: Ui, id: &Id) {
    let op = scormcraft_edit::remove_layer(&doc.course.peek(), &doc.slide.peek(), id);
    doc.edit(op, None);
    doc.seal();
    ui.layer_eyes.write().remove(id);
    doc.fix_selection();
}

// ---------------------------------------------------------------------------
// The panel
// ---------------------------------------------------------------------------

#[component]
pub fn LayersPane() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let Some(slide) = doc.current_slide() else { return rsx! {} };
    let active = doc.active_layer();
    let eyes = (ui.layer_eyes)();
    let count = slide.base.layers.len();
    rsx! {
        aside { class: "layers-pane", "aria-label": tr("Layers"),
            div { class: "pane-title",
                span { {tr("Layers")} }
                span { class: "layers-pane-tools",
                    super::popout::PopOutButton { which: super::ui::Popout::Layers }
                    button { r#type: "button", class: "tool", title: tr("New layer"), "aria-label": tr("New layer"), onclick: move |_| add_layer(doc),
                        Icon { name: "add", size: 18 }
                    }
                    button { r#type: "button", class: "tool", title: tr("Close"), "aria-label": tr("Close layers"), onclick: move |_| ui.layers_pane.set(false),
                        Icon { name: "close", size: 18 }
                    }
                }
            }
            ol { class: "layers-list",
                // Top of the stack first, as in a design tool.
                for (i, layer) in slide.base.layers.iter().enumerate().rev() {
                    LayerRow {
                        key: "{layer.id}",
                        layer: layer.clone(),
                        active: active.as_ref() == Some(&layer.id),
                        shown: eyes.contains(&layer.id),
                        can_up: i + 1 < count,
                        can_down: i > 0,
                    }
                }
                li { class: if active.is_none() { "layer-row base active" } else { "layer-row base" },
                    span { class: "layer-eye-gap" }
                    button { r#type: "button", class: "layer-name", onclick: move |_| doc.edit_layer(None),
                        Icon { name: "slide", size: 16 }
                        span { {tr("Base layer")} }
                    }
                }
            }
            if count == 0 {
                p { class: "layers-hint", {tr("Layers hold pop-ups, feedback and other content that appears on top of the slide, shown by a trigger.")} }
            }
            super::objects::ObjectsList {}
        }
    }
}

#[component]
fn LayerRow(layer: SlideLayer, active: bool, shown: bool, can_up: bool, can_down: bool) -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let mut renaming = use_signal(|| false);
    let id = layer.id.clone();
    let (select_id, eye_id, rename_id, up_id, down_id, dup_id, props_id, del_id) =
        (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let visible = shown || active;
    let mut class = String::from("layer-row");
    if active {
        class.push_str(" active");
    }
    rsx! {
        li { class: "{class}",
            button {
                r#type: "button",
                class: if visible { "layer-eye on" } else { "layer-eye" },
                // The eye is a view setting: say so, since an imported layer
                // with its eye off reads as "hidden" otherwise.
                title: if active {
                    tr("The layer being edited is always shown")
                } else if visible {
                    tr("Shown while you edit. Click to hide it here; learners see it when a trigger shows it")
                } else {
                    tr("Hidden while you edit. Click to show it here; learners see it when a trigger shows it")
                },
                "aria-label": trf!("Show {name} while editing", name = layer.name),
                "aria-pressed": if visible { "true" } else { "false" },
                disabled: active,
                onclick: move |_| {
                    let mut set = ui.layer_eyes.write();
                    if !set.remove(&eye_id) {
                        set.insert(eye_id.clone());
                    }
                },
                Icon { name: if visible { "eye" } else { "eye-off" }, size: 16 }
            }
            if renaming() {
                RenameField {
                    value: layer.name.clone(),
                    on_done: move |name: Option<String>| {
                        if let Some(name) = name {
                            patch_layer(doc, &rename_id, "name", |l| l.name = name);
                            doc.seal();
                        }
                        renaming.set(false);
                    },
                }
            } else {
                button {
                    r#type: "button",
                    class: "layer-name",
                    title: tr("Click to edit this layer, double-click or press F2 to rename"),
                    "aria-current": if active { "true" } else { "false" },
                    onclick: move |_| doc.edit_layer(Some(select_id.clone())),
                    ondoubleclick: move |_| renaming.set(true),
                    onkeydown: move |e| if e.key() == Key::F2 {
                        e.prevent_default();
                        renaming.set(true);
                    },
                    Icon { name: "layers", size: 16 }
                    span { "{layer.name}" }
                    if layer.is_dialog { em { title: tr("Modal: dims the slide behind it"), {tr("Modal")} } }
                }
            }
            if active && !renaming() {
                span { class: "layer-actions",
                    button { r#type: "button", class: "tool", title: tr("Move up"), "aria-label": tr("Move layer up"), disabled: !can_up,
                        onclick: move |_| {
                            actions::patch_slide(doc, "layers", |s| { move_layer(s, &up_id, true); });
                            doc.seal();
                        },
                        Icon { name: "arrow-up", size: 16 }
                    }
                    button { r#type: "button", class: "tool", title: tr("Move down"), "aria-label": tr("Move layer down"), disabled: !can_down,
                        onclick: move |_| {
                            actions::patch_slide(doc, "layers", |s| { move_layer(s, &down_id, false); });
                            doc.seal();
                        },
                        Icon { name: "arrow-down", size: 16 }
                    }
                    button { r#type: "button", class: "tool", title: tr("Duplicate layer"), "aria-label": tr("Duplicate layer"), onclick: move |_| duplicate_layer(doc, &dup_id),
                        Icon { name: "duplicate", size: 16 }
                    }
                    button { r#type: "button", class: "tool", title: tr("Layer properties"), "aria-label": tr("Layer properties"), onclick: move |_| ui.layer_props.set(Some(props_id.clone())),
                        Icon { name: "settings", size: 16 }
                    }
                    button { r#type: "button", class: "tool", title: tr("Delete layer"), "aria-label": tr("Delete layer"), onclick: move |_| delete_layer(doc, ui, &del_id),
                        Icon { name: "delete", size: 16 }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Layer Properties
// ---------------------------------------------------------------------------

const ANCHORS: [(Anchor, &str, &str); 5] = [
    (Anchor::TopLeft, "top-left", mark("Top left")),
    (Anchor::TopRight, "top-right", mark("Top right")),
    (Anchor::BottomLeft, "bottom-left", mark("Bottom left")),
    (Anchor::BottomRight, "bottom-right", mark("Bottom right")),
    (Anchor::Center, "center", mark("Centre")),
];

fn anchor_options() -> Vec<(String, String)> {
    ANCHORS.iter().map(|(_, v, l)| ((*v).to_owned(), tr(l).to_owned())).collect()
}

fn anchor_value(a: Option<Anchor>) -> String {
    ANCHORS.iter().find(|(x, _, _)| Some(*x) == a).map(|(_, v, _)| *v).unwrap_or("top-left").to_owned()
}

fn parse_anchor(v: &str) -> Option<Anchor> {
    ANCHORS.iter().find(|(_, x, _)| *x == v).map(|(a, _, _)| *a)
}

/// Every behaviour the player gives a layer, as one dialog. Opened from the
/// Layers panel; closed when [`Ui::layer_props`] is `None`.
#[component]
pub fn LayerProps() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let Some(id) = (ui.layer_props)() else { return rsx! {} };
    let Some(layer) = doc.current_slide().and_then(|s| s.base.layers.into_iter().find(|l| l.id == id)) else {
        return rsx! {};
    };
    let flag = {
        let id = id.clone();
        move |field: &'static str, set: fn(&mut SlideLayer, bool)| {
            let id = id.clone();
            move |v: bool| {
                patch_layer(doc, &id, field, |l| set(l, v));
                doc.seal();
            }
        }
    };
    let partial = layer.width_pct.is_some() || layer.height_pct.is_some() || layer.anchor.is_some();
    let size_id = id.clone();
    let (w_id, h_id, anchor_id, name_id, revisit_id) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let del_id = id.clone();
    let done = move |_| doc.seal();
    rsx! {
        Dialog { title: tr("Layer Properties"), on_close: move |_| ui.layer_props.set(None),
            Text {
                label: tr("Name"),
                value: layer.name.clone(),
                on_change: move |v: String| if !v.trim().is_empty() { patch_layer(doc, &name_id, "name", |l| l.name = v.trim().to_owned()) },
                on_done: done,
            }
            Section { title: tr("When it appears"),
                Toggle {
                    label: tr("Show layer when the timeline starts"),
                    hint: tr("Otherwise a trigger shows it."),
                    value: layer.visible,
                    on_change: flag("visible", |l, v| l.visible = v),
                }
                Toggle {
                    label: tr("Hide layer when the timeline ends"),
                    value: layer.hide_on_timeline_end,
                    on_change: flag("hideOnTimelineEnd", |l, v| l.hide_on_timeline_end = v),
                }
                Choice {
                    label: tr("When the slide is revisited"),
                    value: if layer.revisit_behavior == LayerRevisit::Resume { "resume" } else { "reset" },
                    options: vec![("reset".into(), tr("Reset to its initial state").into()), ("resume".into(), tr("Resume where it was left").into())],
                    on_change: move |v: String| {
                        patch_layer(doc, &revisit_id, "revisitBehavior", |l| l.revisit_behavior = if v == "resume" { LayerRevisit::Resume } else { LayerRevisit::Reset });
                        doc.seal();
                    },
                }
            }
            Section { title: tr("While it is showing"),
                Toggle {
                    label: tr("Modal: dim the slide behind it"),
                    hint: tr("Shows the layer as a dialog and blocks the slide behind it."),
                    value: layer.is_dialog,
                    on_change: flag("isDialog", |l, v| l.is_dialog = v),
                }
                Toggle {
                    label: tr("Prevent clicking on the base layer"),
                    value: layer.prevent_base_interaction,
                    on_change: flag("preventBaseInteraction", |l, v| l.prevent_base_interaction = v),
                }
                Toggle {
                    label: tr("Hide objects on the base layer"),
                    value: layer.hide_base_objects,
                    on_change: flag("hideBaseObjects", |l, v| l.hide_base_objects = v),
                }
                Toggle {
                    label: tr("Hide other layers"),
                    value: layer.hide_other_layers,
                    on_change: flag("hideOtherLayers", |l, v| l.hide_other_layers = v),
                }
                Toggle {
                    label: tr("Pause the base layer's timeline"),
                    value: layer.pause_base_timeline,
                    on_change: flag("pauseBaseTimeline", |l, v| l.pause_base_timeline = v),
                }
            }
            Section { title: tr("Size"),
                Choice {
                    label: tr("Layer size"),
                    value: if partial { "custom" } else { "full" },
                    options: vec![("full".into(), tr("Full slide").into()), ("custom".into(), tr("Part of the slide").into())],
                    on_change: move |v: String| {
                        patch_layer(doc, &size_id, "size", |l| {
                            if v == "custom" {
                                l.width_pct = Some(60.0);
                                l.height_pct = Some(60.0);
                                l.anchor = Some(Anchor::Center);
                            } else {
                                l.width_pct = None;
                                l.height_pct = None;
                                l.anchor = None;
                            }
                        });
                        doc.seal();
                    },
                }
                if partial {
                    Number {
                        label: tr("Width"),
                        unit: "%",
                        value: layer.width_pct.unwrap_or(100.0),
                        on_change: move |v: f64| patch_layer(doc, &w_id, "widthPct", |l| l.width_pct = Some(v.clamp(1.0, 100.0))),
                        on_done: done,
                    }
                    Number {
                        label: tr("Height"),
                        unit: "%",
                        value: layer.height_pct.unwrap_or(100.0),
                        on_change: move |v: f64| patch_layer(doc, &h_id, "heightPct", |l| l.height_pct = Some(v.clamp(1.0, 100.0))),
                        on_done: done,
                    }
                    Choice {
                        label: tr("Pinned to"),
                        value: anchor_value(layer.anchor),
                        options: anchor_options(),
                        on_change: move |v: String| {
                            patch_layer(doc, &anchor_id, "anchor", |l| l.anchor = parse_anchor(&v));
                            doc.seal();
                        },
                    }
                }
            }
            div { class: "props-actions",
                button { r#type: "button", class: "studio-button ghost", onclick: move |_| {
                    delete_layer(doc, ui, &del_id);
                    ui.layer_props.set(None);
                }, {tr("Delete layer")} }
                span { class: "studio-spacer" }
                button { r#type: "button", class: "studio-button", onclick: move |_| ui.layer_props.set(None), {tr("Done")} }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn text(n: u32) -> serde_json::Value {
        json!({ "id": id(n), "type": "text", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 },
                "content": { "en": "<p>x</p>" } })
    }

    /// A slide with base block 40, layers 50 (block 51) and 52 (block 53),
    /// and triggers touching each.
    fn slide() -> Slide {
        serde_json::from_value(json!({
            "id": id(1), "name": "s", "type": "content",
            "blocks": [text(40)],
            "layers": [
                { "id": id(50), "name": "Layer 1", "blocks": [text(51)] },
                { "id": id(52), "name": "Layer 2", "blocks": [text(53)] }
            ],
            "timeline": { "duration": 0, "entries": [
                { "objectId": id(40), "startTime": 0, "duration": 100 },
                { "objectId": id(51), "startTime": 0, "duration": 100 }], "cuePoints": [],
                "autoAdvance": false, "loop": false },
            "triggers": [
                { "id": id(60), "event": { "type": "click", "targetId": id(40) },
                  "actions": [{ "type": "showLayer", "layerId": id(50) }, { "type": "showLayer", "layerId": id(52) }] },
                { "id": id(61), "event": { "type": "click", "targetId": id(51) },
                  "actions": [{ "type": "hideLayer", "layerId": id(52) }] },
                { "id": id(62), "event": { "type": "slideStart" },
                  "actions": [{ "type": "toggleLayer", "layerId": id(50) }] },
                { "id": id(63), "event": { "type": "slideEnd" },
                  "actions": [{ "type": "setState", "targetId": id(51), "state": "hover" }] }
            ]
        }))
        .unwrap()
    }

    fn lid(n: u32) -> Id {
        Id::try_from(id(n)).unwrap()
    }

    #[test]
    fn new_layers_get_unused_names() {
        let mut s = slide();
        assert_eq!(new_layer(&s).name, "Layer 3");
        s.base.layers[0].name = "Layer 3".into();
        assert_eq!(new_layer(&s).name, "Layer 4");
        assert!(!new_layer(&s).visible, "a new layer waits for a trigger");
    }

    #[test]
    fn layers_swap_with_their_neighbours() {
        let mut s = slide();
        assert!(!move_layer(&mut s, &lid(52), true), "already on top");
        assert!(!move_layer(&mut s, &lid(50), false), "already at the bottom");
        assert!(move_layer(&mut s, &lid(50), true));
        let order: Vec<_> = s.base.layers.iter().map(|l| l.id.clone()).collect();
        assert_eq!(order, [lid(52), lid(50)]);
    }

    #[test]
    fn a_copy_has_fresh_ids_throughout() {
        let s = slide();
        let copy = copy_of(&s, &lid(50)).unwrap();
        assert_eq!(copy.name, "Layer 1 copy");
        assert_ne!(copy.id, lid(50));
        assert_eq!(copy.blocks.len(), 1);
        assert_ne!(copy.blocks[0].id(), &lid(51));
    }

    #[test]
    fn edits_land_in_the_active_layer() {
        let s = slide();
        assert_eq!(edit_blocks(&s, None)[0].id(), &lid(40));
        assert_eq!(edit_blocks(&s, Some(&lid(52)))[0].id(), &lid(53));
        // A layer from another slide falls back to the base.
        assert_eq!(edit_blocks(&s, Some(&lid(99)))[0].id(), &lid(40));
        assert_eq!(parent_of(&lid(1), None), Parent::Slide(lid(1)));
        assert_eq!(parent_of(&lid(1), Some(&lid(50))), Parent::Layer(lid(50)));
    }

    #[test]
    fn the_timeline_scope_follows_the_active_layer() {
        let mut s = slide();
        // The base layer: slide timeline and blocks.
        assert_eq!(edit_timeline(&s, None).map(|t| t.entries.len()), Some(2));
        scope_mut(&mut s, None).blocks.clear();
        assert!(s.base.blocks.is_empty() && s.base.layers[0].blocks.len() == 1);

        // A layer with no timeline of its own gets one on demand, and only it.
        assert!(edit_timeline(&s, Some(&lid(52))).is_none());
        let scope = scope_mut(&mut s, Some(&lid(52)));
        scope.timeline.get_or_insert_with(Timeline::default).duration = 4000.0;
        scope.blocks.pop();
        assert_eq!(s.base.layers[1].timeline.as_ref().map(|t| t.duration), Some(4000.0));
        assert!(s.base.layers[1].blocks.is_empty());
        assert_eq!(s.base.timeline.as_ref().map(|t| t.duration), Some(0.0), "the base timeline is untouched");
        assert_eq!(edit_length(&s, Some(&lid(52))), 4000.0);

        // A layer from another slide falls back to the base, like `edit_blocks`.
        assert_eq!(edit_timeline(&s, Some(&lid(99))).map(|t| t.entries.len()), Some(2));
    }

    #[test]
    fn the_active_and_eyed_layers_are_painted_in_stack_order() {
        let s = slide();
        let eyes = BTreeSet::from([lid(52)]);
        assert_eq!(shown_layers(&s, None, &eyes), [lid(52)]);
        assert_eq!(shown_layers(&s, Some(&lid(50)), &eyes), [lid(50), lid(52)]);
        assert!(shown_layers(&s, None, &BTreeSet::new()).is_empty());
    }

    #[test]
    fn anchors_round_trip_through_their_option_values() {
        for (a, v, _) in ANCHORS {
            assert_eq!(parse_anchor(v), Some(a));
            assert_eq!(anchor_value(Some(a)), v);
        }
        assert_eq!(parse_anchor("elsewhere"), None);
    }
}
