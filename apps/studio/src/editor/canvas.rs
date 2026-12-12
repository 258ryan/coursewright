//! The slide canvas: the player's own renderer in editing mode, with an
//! overlay that handles selection, moving and resizing. While the
//! timeline's playhead is set, it shows the slide at that moment.

mod drag;
mod flow;
mod frame;
mod geom;
mod inline_text;
mod motion_overlay;
mod tools;

use std::collections::BTreeSet;
use std::rc::Rc;

use dioxus::prelude::*;
use scormcraft_core::schema::{Block, BlockKind, ContainerLayout, StageSize};
use scormcraft_core::Id;
use scormcraft_edit::{find_block, Op};
use scormcraft_render::components::{Env, Stage, View};
use scormcraft_render::css::BaseUrl;

use self::drag::{Drag, DragKind, Landing, Pointer, Scene};
use self::flow::{FlowHit, Measured};
use self::frame::SelectionFrame;
use self::geom::{block_bounds, block_rect, union_all, Guide, Rect};
use self::inline_text::InlineText;
use self::motion_overlay::MotionOverlay;
pub use self::tools::{AlignMenu, FlipTools, GridMenuItems};
use super::a11y;
use super::actions::{self, Arrange};
use super::icons::Icon;
use super::flow as model;
use super::layers;
use super::ui::{Ui, Zoom};
use super::Doc;
use crate::i18n::tr;
use crate::trf;

/// Arrow-key nudge, and with Shift, in stage pixels.
const NUDGE: f64 = 1.0;
const NUDGE_FAR: f64 = 10.0;
/// Extra margin when fitting the stage to the canvas, in screen pixels (the
/// canvas has its own 24px padding, which `onresize` already leaves out), and
/// the zoom range.
const FIT_MARGIN: f64 = 0.0;
const MIN_ZOOM: f64 = 0.1;
const MAX_ZOOM: f64 = 4.0;
/// How long after an edit the canvas reads flow layout a second time.
const LAYOUT_SETTLE_MS: u32 = 150;

/// The zoom that fits the stage in a canvas of `width` x `height`.
fn fit_scale(width: f64, height: f64, stage: StageSize) -> f64 {
    let s = ((width - FIT_MARGIN) / stage.width as f64).min((height - FIT_MARGIN) / stage.height as f64);
    s.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// What a drag can see of the slide being edited. Holding Alt or ⌘ turns
/// snapping off for the drag.
fn scene_of(doc: Doc, ui: Ui, free: bool, scale: f64, measured: &Measured) -> Scene {
    let stage = doc.course.peek().stage_size;
    let slide = doc.current_slide();
    let active = doc.active_layer();
    // Blocks in flow are where the browser put them.
    let blocks = slide
        .iter()
        .flat_map(|s| flow::hit_list(layers::edit_blocks(s, active.as_ref()), measured))
        .filter(|(b, _)| b.base.visible)
        .map(|(b, hit)| (b.id().clone(), hit.map_or_else(|| block_bounds(&b), |h| h.rect), b.base.locked))
        .collect();
    let grid = (*ui.grid_snap.peek() && !free).then(|| *ui.grid_size.peek() as f64);
    Scene {
        stage: Rect::new(0.0, 0.0, stage.width as f64, stage.height as f64),
        blocks,
        guides: *ui.snap_guides.peek() && !free,
        grid,
        threshold: geom::SNAP_PX / scale,
        scale,
    }
}

#[component]
pub fn Canvas() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let tenant = doc.tenant.read().clone();
    let mut view = use_signal(View::default);
    use_context_provider(|| Env {
        course: doc.course,
        assets: BaseUrl(crate::api::media_base(&tenant)),
        locale: doc.course.peek().metadata.language.to_string(),
        view,
        emit: Callback::new(|_| {}),
        editing: true,
    });
    // Follow the timeline's playhead: the slide at that moment, or at rest.
    // Paint the layer being edited and any others whose eye is on; a layer
    // being edited shares the playhead with its own timeline.
    use_effect(move || {
        let p = (ui.playhead)();
        let active = doc.active_layer();
        let shown = doc.current_slide().map(|s| layers::shown_layers(&s, active.as_ref(), &(ui.layer_eyes)())).unwrap_or_default();
        let layer_ms = p.zip(active).into_iter().map(|(t, l)| (l, t)).collect();
        let next = View { slide_ms: p.unwrap_or(0.0), timed: p.is_some(), layers: shown, layer_ms, ..View::default() };
        if *view.peek() != next {
            view.set(next);
        }
    });
    // Forget a layer that is no longer the slide's, so coming back to a
    // slide doesn't resume editing a layer from long ago.
    use_effect(move || {
        let mut layer = doc.layer;
        if layer.read().is_some() && doc.active_layer().is_none() {
            layer.set(None);
        }
    });
    let mut area = use_signal(|| (0.0f64, 0.0f64));
    let mut drag = use_signal(|| None::<Drag>);
    let mut menu = use_signal(|| None::<(f64, f64)>);
    // Smart guides and the marquee, drawn while a drag is under way.
    let mut guides = use_signal(Vec::<Guide>::new);
    let mut marquee = use_signal(|| None::<Rect>);
    // The motion path bend point selected for deleting, as (path, index).
    let mut bend = use_signal(|| None::<(Id, usize)>);
    // The overlay's element, to turn client coordinates into stage ones.
    let mut overlay = use_signal(|| None::<Rc<MountedData>>);
    // Where blocks in flow containers were drawn, for their hit boxes and frames.
    let mut measured = use_signal(Measured::new);
    // Where a dragged flow child would land, and what to say about a move.
    let mut landing = use_signal(|| None::<Landing>);
    // The text block being edited in place.
    let mut editing = use_signal(|| None::<Id>);
    let stage = doc.course.read().stage_size;
    let (w, h) = area();
    let scale = match (ui.zoom)() {
        Zoom::Fit => fit_scale(w, h, stage),
        Zoom::Percent(p) => (p as f64 / 100.0).clamp(MIN_ZOOM, MAX_ZOOM),
    };
    // Every hook runs before any early return, so their order never changes.
    use_effect(use_reactive!(|scale| ui.painted_zoom.set(scale)));
    // Flow children are laid out by the browser: read where they landed
    // after anything that can move them, and once more when images and
    // fonts have settled.
    use_effect(use_reactive!(|scale| {
        let _ = scale;
        let active = doc.active_layer();
        let flowing = doc.current_slide().is_some_and(|s| flow::has_flow(layers::edit_blocks(&s, active.as_ref())));
        let _ = ((ui.playhead)(), (ui.state_preview)());
        let width = doc.course.peek().stage_size.width as f64;
        // The canvas may be gone by the second read (the phone view, Story
        // View), and its signal with it.
        let read = move || async move {
            let next = if flowing { flow::measure(width).await } else { Measured::new() };
            if measured.try_peek().is_ok_and(|m| *m != next) {
                measured.set(next);
            }
        };
        // Tasks of the canvas: they stop with it.
        spawn(async move {
            read().await;
            if flowing {
                scormcraft_platform::sleep(LAYOUT_SETTLE_MS).await;
                read().await;
            }
        });
    }));

    let Some(slide) = doc.current_slide() else {
        return rsx! { main { class: "canvas", {tr("No slide selected.")} } };
    };
    let selection: BTreeSet<Id> = doc.selection.read().iter().cloned().collect();
    let primary = doc.selection.read().first().cloned();
    // The blocks being edited: the slide's, or those of the active layer.
    let active = doc.active_layer();
    let blocks = layers::edit_blocks(&slide, active.as_ref());
    // Every box the canvas can hit: the blocks, then those in flow inside them.
    let hits = flow::hit_list(blocks, &measured());
    let picked: Vec<&(Block, Option<FlowHit>)> = hits.iter().filter(|(b, _)| selection.contains(b.id())).collect();
    // A selection that includes a block in flow can't be dragged or turned
    // as a whole, only moved within its container.
    let any_flow = picked.iter().any(|(_, h)| h.is_some());
    let movable: Vec<Block> = picked.iter().map(|(b, _)| b).filter(|b| !b.base.locked && !any_flow).cloned().collect();
    let editing_id = editing();
    // One block's frame turns with it; several share an upright one.
    let frame = match picked.as_slice() {
        [] => None,
        [(b, _)] if editing_id.as_ref() == Some(b.id()) => None,
        [(_, Some(h))] => Some((h.rect, 0.0, false)),
        [(b, None)] => Some((block_rect(b), b.base.rotation, false)),
        many => union_all(many.iter().map(|(b, h)| h.as_ref().map_or_else(|| block_bounds(b), |h| h.rect))).map(|r| (r, 0.0, true)),
    };
    let frame_flow = match picked.as_slice() {
        [(b, Some(h))] if !b.base.locked => Some(h.layout),
        _ => None,
    };
    let motion = match picked.as_slice() {
        [(b, None)] if !b.base.motion_paths.is_empty() => Some(b.clone()),
        _ => None,
    };
    let edited = editing_id.as_ref().and_then(|id| blocks.iter().find(|b| b.id() == id)).cloned();
    let layer_name = active.as_ref().and_then(|id| slide.base.layers.iter().find(|l| &l.id == id)).map(|l| l.name.clone());
    let grid = (ui.grid_show)().then(|| (ui.grid_size)() as f64);

    let on_move = move |e: PointerEvent| {
        let Some(d) = drag.peek().clone() else { return };
        let p = e.client_coordinates();
        let delta = ((p.x - d.start.0) / scale, (p.y - d.start.1) / scale);
        let pointer = Pointer { delta, at: (d.anchor.0 + delta.0, d.anchor.1 + delta.1), shift: e.modifiers().shift() };
        let free = e.modifiers().alt() || e.modifiers().meta();
        let out = drag::apply(doc, &d, &pointer, &scene_of(doc, ui, free, scale, &measured.peek()));
        if *guides.peek() != out.guides {
            guides.set(out.guides);
        }
        if *marquee.peek() != out.marquee {
            marquee.set(out.marquee);
        }
        if *landing.peek() != out.drop {
            landing.set(out.drop);
        }
    };
    // Ending a drag on the canvas drops a flow child where the bar is;
    // leaving the canvas cancels that.
    let mut end_drag = move |drop_it: bool| {
        if drag.peek().is_some() {
            drag.set(None);
            guides.set(Vec::new());
            marquee.set(None);
            let target = landing.peek().clone();
            landing.set(None);
            if let Some(l) = target.filter(|_| drop_it) {
                // Bound first, so the course isn't still borrowed when the edit writes it.
                let op = model::move_before_op(&doc.course.peek(), &l.dragged, l.before.as_ref());
                if let Some(op) = op {
                    doc.edit(op, None);
                }
            }
            doc.seal();
        }
    };

    rsx! {
        main {
            class: if (ui.zoom)() == Zoom::Fit { "canvas fit" } else { "canvas" },
            tabindex: "0",
            "aria-label": tr("Slide canvas"),
            onkeydown: move |e: KeyboardEvent| canvas_keys(ui, doc, bend, measured, e),
            onresize: move |e| {
                if let Ok(size) = e.get_content_box_size() {
                    area.set((size.width, size.height));
                }
            },
            onpointermove: on_move,
            onpointerup: move |_| end_drag(true),
            onpointerleave: move |_| end_drag(false),
            onclick: move |_| menu.set(None),
            div {
                class: "canvas-scaler",
                style: "width:{stage.width as f64 * scale}px;height:{stage.height as f64 * scale}px;",
                div {
                    style: "position:relative;transform:scale({scale});transform-origin:0 0;width:{stage.width}px;height:{stage.height}px;",
                    div { class: if layer_name.is_some() { "canvas-stage editing-layer" } else { "canvas-stage" }, style: "pointer-events:none;",
                        Stage { slide_id: slide.id().clone() }
                    }
                    if let Some(prompt) = question_prompt(&slide) {
                        div { class: "canvas-question",
                            strong { {tr("Question")} }
                            span { "{prompt}" }
                            span { class: "studio-muted", {tr("Learners answer in the player's question panel. Edit it in Slide Properties, on the right.")} }
                        }
                    }
                    div {
                        class: "canvas-overlay",
                        style: "{grid_style(grid, scale)}",
                        onmounted: move |e| overlay.set(Some(e.data())),
                        // Empty canvas: clear the selection and start a marquee.
                        onpointerdown: move |e: PointerEvent| {
                            menu.set(None);
                            bend.set(None);
                            editing.set(None);
                            if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Secondary) {
                                return;
                            }
                            let add = e.modifiers().shift();
                            let base = doc.selection.peek().clone();
                            if !add {
                                doc.select(vec![]);
                            }
                            let (p, at) = (e.client_coordinates(), e.element_coordinates());
                            drag.set(Some(Drag {
                                kind: DragKind::Marquee { base },
                                start: (p.x, p.y),
                                anchor: (at.x, at.y),
                                originals: Vec::new(),
                                key: String::new(),
                            }));
                        },
                        for (block, hit) in hits.iter() {
                            HitBox {
                                key: "{block.id()}",
                                block: block.clone(),
                                hit: hit.clone(),
                                selected: selection.contains(block.id()),
                                primary: primary.as_ref() == Some(block.id()),
                                drag, scale, menu, bend, editing,
                            }
                        }
                        if let Some(l) = landing() {
                            div { class: "canvas-drop-bar", style: "left:{l.bar.x}px;top:{l.bar.y}px;width:{l.bar.w}px;height:{l.bar.h}px;" }
                        }
                        if let Some(r) = marquee() {
                            div { class: "canvas-marquee", style: "left:{r.x}px;top:{r.y}px;width:{r.w}px;height:{r.h}px;border-width:{1.0 / scale}px;" }
                        }
                        if let Some((rect, rotation, group)) = frame {
                            SelectionFrame { rect, rotation, group, movable: movable.clone(), scale, drag, flow: frame_flow }
                        }
                        if let Some(b) = motion {
                            MotionOverlay { block: b, scale, drag, bend, overlay }
                        }
                        for g in guides() {
                            div { class: "canvas-guide", style: "{guide_style(&g, scale)}" }
                        }
                        if let Some(b) = edited {
                            InlineText { key: "{b.id()}", block: b, on_done: move |_| editing.set(None) }
                        }
                    }
                    super::review::CanvasPins { scale }
                }
            }
            if let Some(name) = &layer_name {
                div { class: "canvas-layer-bar",
                    Icon { name: "layers", size: 16 }
                    span { {tr("Editing layer")} " " strong { "{name}" } }
                    button { r#type: "button", onclick: move |_| doc.edit_layer(None), {tr("Back to base layer")} }
                }
            }
            if let Some((x, y)) = menu() {
                BlockMenu { x, y, on_close: move |_| menu.set(None) }
            }
        }
    }
}

/// The grid painted over the stage, one line every `size` stage pixels.
fn grid_style(size: Option<f64>, scale: f64) -> String {
    let Some(g) = size else { return String::new() };
    let line = format!("var(--accent-ring) {}px, transparent {}px", 1.0 / scale, 1.0 / scale);
    format!("background-image:linear-gradient(to right,{line}),linear-gradient(to bottom,{line});background-size:{g}px {g}px;")
}

/// A smart guide: a thin line on the stage.
fn guide_style(g: &Guide, scale: f64) -> String {
    let t = 1.0 / scale;
    if g.vertical {
        format!("left:{}px;top:{}px;width:{t}px;height:{}px;", g.at - t / 2.0, g.from, g.to - g.from)
    } else {
        format!("left:{}px;top:{}px;width:{}px;height:{t}px;", g.from, g.at - t / 2.0, g.to - g.from)
    }
}

/// The prompt of a question slide, shown on the canvas so the slide
/// isn't blank while editing.
fn question_prompt(slide: &scormcraft_core::schema::Slide) -> Option<String> {
    match &slide.kind {
        // A question placed on the slide shows there.
        scormcraft_core::schema::SlideKind::Quiz { question } if question.base.placement.is_some() => None,
        scormcraft_core::schema::SlideKind::Quiz { question } => {
            Some(scormcraft_render::html::plain(question.base.prompt.0.values().next().map(String::as_str).unwrap_or("")))
        }
        scormcraft_core::schema::SlideKind::QuizPool { .. } => Some(tr("Drawn from a question pool").into()),
        _ => None,
    }
}

/// The selection after pressing on `id`: with `additive` (Shift, or ⌘/Ctrl)
/// it toggles `id`; a plain press selects only it unless it is already part
/// of the selection.
fn select_on_press(current: &[Id], id: &Id, additive: bool) -> Vec<Id> {
    let mut sel = current.to_vec();
    if additive {
        if let Some(i) = sel.iter().position(|x| x == id) { sel.remove(i); } else { sel.push(id.clone()); }
    } else if !sel.contains(id) {
        sel = vec![id.clone()];
    }
    sel
}

/// Undo key for one drag or nudge of `ids`: moving a different selection
/// is a different undo step.
fn selection_key(prefix: &str, ids: &[Id]) -> String {
    format!("{prefix}-{}", ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(","))
}

#[component]
fn HitBox(
    block: Block,
    /// Set for a block in a flow container: where it is drawn, and where it
    /// can be moved to. Such a block has no stored position.
    hit: Option<FlowHit>,
    selected: bool,
    primary: bool,
    drag: Signal<Option<Drag>>,
    scale: f64,
    menu: Signal<Option<(f64, f64)>>,
    bend: Signal<Option<(Id, usize)>>,
    editing: Signal<Option<Id>>,
) -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let b = &block.base;
    let style = match &hit {
        Some(h) => format!(
            "left:{}px;top:{}px;width:{}px;height:{}px;outline-width:{}px;",
            h.rect.x, h.rect.y, h.rect.w, h.rect.h, 1.5 / scale
        ),
        None => format!(
            "left:{}px;top:{}px;width:{}px;height:{}px;transform:rotate({}deg);outline-width:{}px;",
            b.position.x, b.position.y, b.size.width, b.size.height, b.rotation, 1.5 / scale
        ),
    };
    let is_stack = matches!(&block.kind, BlockKind::Container { layout, .. } if layout.is_flow());
    let label = b.name.clone().unwrap_or_else(|| crate::editor::inspector::type_label(block.kind.type_name()));
    let locked = b.locked;
    let spoken = if locked { trf!("{name} (locked)", name = label) } else { label.clone() };
    // Text in flow is edited in the Format pane: its box isn't where it's stored.
    let is_text = matches!(block.kind, BlockKind::Text { .. }) && hit.is_none();
    let id = block.id().clone();
    let menu_id = id.clone();
    let (focus_id, key_id, dom_id) = (id.clone(), id.clone(), format!("hit-{id}"));
    // A press focuses the box too; only focus that came from Tab selects.
    let mut pressed = use_signal(|| false);
    // A box deleted while it has focus would strand the keyboard on the page.
    use_drop({
        let dom_id = dom_id.clone();
        move || {
            super::a11y::refocus_if_lost(&dom_id, "main.canvas");
        }
    });
    let class = match (selected, primary, is_stack) {
        (true, true, false) => "canvas-hit selected primary",
        (true, false, false) => "canvas-hit selected secondary",
        (true, true, true) => "canvas-hit selected primary stack",
        (true, false, true) => "canvas-hit selected secondary stack",
        (false, _, true) => "canvas-hit stack",
        _ => "canvas-hit",
    };
    rsx! {
        div {
            id: "{dom_id}",
            class: "{class}",
            style: "{style}",
            title: "{label}",
            // Tab walks the blocks in stacking order and selects each; the
            // arrow keys then nudge it (the canvas handles them), Enter opens
            // it for editing, and the menu key opens its commands.
            tabindex: "0",
            role: "button",
            "aria-label": "{spoken}",
            "aria-pressed": if selected { "true" } else { "false" },
            "aria-keyshortcuts": "ArrowUp ArrowDown ArrowLeft ArrowRight Enter Shift+F10",
            "aria-description": hit.is_some().then_some(tr("In a row, column or grid: the arrow keys move it earlier or later")),
            onfocus: move |_| {
                if pressed.replace(false) { return; }
                if !doc.selection.peek().contains(&focus_id) {
                    doc.select(vec![focus_id.clone()]);
                }
            },
            onblur: move |_| pressed.set(false),
            onkeydown: move |e: KeyboardEvent| {
                let menu_key = e.key() == Key::ContextMenu || (e.key() == Key::F10 && e.modifiers().shift());
                if menu_key {
                    e.prevent_default();
                    e.stop_propagation();
                    let (id, anchor) = (key_id.clone(), dom_id.clone());
                    spawn(async move {
                        let (x, y) = a11y::anchor_of(&anchor).await;
                        if !doc.selection.peek().contains(&id) {
                            doc.select(vec![id]);
                        }
                        let mut menu = menu;
                        menu.set(Some((x, y)));
                    });
                } else if e.key() == Key::Enter {
                    e.prevent_default();
                    e.stop_propagation();
                    if is_text && !locked {
                        let mut editing = editing;
                        editing.set(Some(key_id.clone()));
                    } else {
                        ui.format_pane.set(true);
                    }
                }
            },
            onpointerdown: move |e: PointerEvent| {
                pressed.set(true);
                e.stop_propagation();
                let mut menu = menu;
                let mut bend = bend;
                let mut editing = editing;
                menu.set(None);
                bend.set(None);
                editing.set(None);
                if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Secondary) {
                    return;
                }
                let m = e.modifiers();
                let sel = select_on_press(&doc.selection.peek(), &id, m.shift() || m.meta() || m.ctrl());
                doc.select(sel.clone());
                // A block just taken out of the selection isn't dragged.
                if locked || !sel.contains(&id) { return; }
                let p = e.client_coordinates();
                // A block in flow isn't moved; dragging it picks a new place
                // among its siblings.
                if let (Some(h), [only]) = (&hit, sel.as_slice()) {
                    let local = e.element_coordinates();
                    let kind = DragKind::Reorder { dragged: only.clone(), layout: h.layout, siblings: h.siblings.clone() };
                    drag.set(Some(Drag { kind, start: (p.x, p.y), anchor: (h.rect.x + local.x, h.rect.y + local.y), originals: Vec::new(), key: String::new() }));
                    return;
                }
                // Locked blocks in the selection stay put, and so do those in flow.
                let course = doc.course.peek().clone();
                let originals = actions::selected_blocks(doc)
                    .into_iter()
                    .filter(|b| !b.base.locked && model::flow_slot(&course, b.id()).is_none())
                    .collect();
                drag.set(Some(Drag { kind: DragKind::Move, start: (p.x, p.y), anchor: (0.0, 0.0), originals, key: selection_key("move", &sel) }));
            },
            ondoubleclick: move |_| {
                if is_text && !locked {
                    let mut editing = editing;
                    editing.set(Some(block.id().clone()));
                } else {
                    ui.format_pane.set(true);
                }
            },
            oncontextmenu: move |e: MouseEvent| {
                e.prevent_default();
                e.stop_propagation();
                if !doc.selection.peek().contains(&menu_id) {
                    doc.select(vec![menu_id.clone()]);
                }
                let p = e.client_coordinates();
                let mut menu = menu;
                menu.set(Some((p.x, p.y)));
            },
        }
    }
}

/// Right-click commands for the selection.
#[component]
fn BlockMenu(x: f64, y: f64, on_close: EventHandler<()>) -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let one = doc.selection.read().len() == 1;
    let can_paste = !ui.clipboard.read().is_empty();
    let run = move |f: &dyn Fn()| {
        f();
        on_close.call(());
    };
    let dom_id = use_hook(|| a11y::next_id("block-menu"));
    let opener = a11y::use_return_focus();
    rsx! {
        div {
            id: "{dom_id}",
            class: "context-menu",
            role: "menu",
            "aria-label": tr("Block commands"),
            style: "position:fixed;left:{x}px;top:{y}px;",
            onmounted: {
                let dom_id = dom_id.clone();
                move |_| a11y::menu_keys(&dom_id, &opener)
            },
            onpointerdown: move |e| e.stop_propagation(),
            onclick: move |e| e.stop_propagation(),
            onkeydown: move |e| {
                // The arrows move between items; they are not for the page behind.
                e.stop_propagation();
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::cut(ui, doc)), {tr("Cut")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::copy(ui, doc)), {tr("Copy")} }
            button { r#type: "button", role: "menuitem", disabled: !can_paste, onclick: move |_| run(&|| actions::paste(ui, doc)), {tr("Paste")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::duplicate(doc)), {tr("Duplicate")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::delete_selected(doc)), {tr("Delete")} }
            hr {}
            button { r#type: "button", role: "menuitem", disabled: !one, onclick: move |_| run(&|| actions::arrange(doc, Arrange::Front)), {tr("Bring to Front")} }
            button { r#type: "button", role: "menuitem", disabled: !one, onclick: move |_| run(&|| actions::arrange(doc, Arrange::Back)), {tr("Send to Back")} }
            hr {}
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::wrap_selection(doc, ContainerLayout::Row)), {tr("Wrap in Row")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| actions::wrap_selection(doc, ContainerLayout::Column)), {tr("Wrap in Column")} }
            hr {}
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| tools::flip_selection(doc, true)), {tr("Flip Horizontal")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| run(&|| tools::flip_selection(doc, false)), {tr("Flip Vertical")} }
            hr {}
            button { r#type: "button", role: "menuitem", onclick: move |_| { ui.format_pane.set(true); on_close.call(()); }, {tr("Format…")} }
        }
    }
}

fn canvas_keys(ui: Ui, doc: Doc, mut bend: Signal<Option<(Id, usize)>>, measured: Signal<Measured>, e: KeyboardEvent) {
    let cmd = e.modifiers().meta() || e.modifiers().ctrl();
    let selected = doc.selection.peek().clone();
    let any = !selected.is_empty();
    let step = if e.modifiers().shift() { NUDGE_FAR } else { NUDGE };
    // A lone block in a flow container is moved in the container, not on the slide.
    let flow_child = match selected.as_slice() {
        [only] => model::flow_slot(&doc.course.peek(), only)
            .filter(|_| find_block(&doc.course.peek(), only).is_some_and(|b| !b.base.locked))
            .map(|slot| (only.clone(), slot)),
        _ => None,
    };
    let shift_in_flow = |how: model::Shift| {
        let Some((id, _)) = &flow_child else { return };
        let op = model::reorder_op(&doc.course.peek(), id, how);
        if let Some(op) = op {
            if doc.edit(op, None) {
                doc.seal();
            }
        }
    };
    // Alt+arrows size it: a fixed size, from where it is drawn now.
    let resize_in_flow = |dw: f64, dh: f64| {
        let Some((id, slot)) = &flow_child else { return };
        let course = doc.course.peek();
        let Some(b) = find_block(&course, id) else { return };
        let (w, h) = measured.peek().get(id).map_or((b.base.size.width, b.base.size.height), |r| (r.w, r.h));
        let next = model::with_fixed_size(b, slot.layout, (dw != 0.0).then_some(w + dw), (dh != 0.0).then_some(h + dh));
        doc.edit(Op::ReplaceBlock { block: next }, Some(&selection_key("resize-key", &selected)));
    };
    let on_stage = |b: &Block| !b.base.locked && model::flow_slot(&doc.course.peek(), b.id()).is_none();
    let nudge = |dx: f64, dy: f64| {
        let ops = actions::selected_blocks(doc).iter().filter(|b| on_stage(b)).map(|b| Op::ReplaceBlock { block: actions::moved(b, dx, dy) }).collect();
        doc.edit(Op::Batch { ops }, Some(&selection_key("nudge", &selected)));
    };
    // Alt+arrows resize instead of moving: the keyboard's resize handle.
    let resize = |dw: f64, dh: f64| {
        let ops = actions::selected_blocks(doc)
            .iter()
            .filter(|b| on_stage(b))
            .map(|b| {
                let mut b = b.clone();
                b.base.size.width = (b.base.size.width + dw).max(1.0).round();
                b.base.size.height = (b.base.size.height + dh).max(1.0).round();
                Op::ReplaceBlock { block: b }
            })
            .collect();
        doc.edit(Op::Batch { ops }, Some(&selection_key("resize-key", &selected)));
    };
    let alt = e.modifiers().alt();
    let letter = |c: &str| matches!(e.key(), Key::Character(ref k) if cmd && k.eq_ignore_ascii_case(c));
    let plain = |c: &str| matches!(e.key(), Key::Character(ref k) if !cmd && !e.modifiers().alt() && k.eq_ignore_ascii_case(c));
    // Delete takes out a selected motion path bend before the block itself.
    let selected_bend = bend.peek().clone().filter(|_| selected.len() == 1);
    match e.key() {
        Key::Delete | Key::Backspace if selected_bend.is_some() => {
            e.prevent_default();
            if let (Some((path, index)), [block]) = (selected_bend, selected.as_slice()) {
                motion_overlay::remove_bend(doc, block, &path, index);
            }
            bend.set(None);
        }
        Key::Delete | Key::Backspace if any => {
            e.prevent_default();
            actions::delete_selected(doc);
        }
        Key::ArrowLeft | Key::ArrowUp if flow_child.is_some() && !alt => {
            e.prevent_default();
            shift_in_flow(if e.modifiers().shift() { model::Shift::First } else { model::Shift::Earlier })
        }
        Key::ArrowRight | Key::ArrowDown if flow_child.is_some() && !alt => {
            e.prevent_default();
            shift_in_flow(if e.modifiers().shift() { model::Shift::Last } else { model::Shift::Later })
        }
        Key::ArrowLeft if flow_child.is_some() => { e.prevent_default(); resize_in_flow(-step, 0.0) }
        Key::ArrowRight if flow_child.is_some() => { e.prevent_default(); resize_in_flow(step, 0.0) }
        Key::ArrowUp if flow_child.is_some() => { e.prevent_default(); resize_in_flow(0.0, -step) }
        Key::ArrowDown if flow_child.is_some() => { e.prevent_default(); resize_in_flow(0.0, step) }
        Key::ArrowLeft if any && alt => { e.prevent_default(); resize(-step, 0.0) }
        Key::ArrowRight if any && alt => { e.prevent_default(); resize(step, 0.0) }
        Key::ArrowUp if any && alt => { e.prevent_default(); resize(0.0, -step) }
        Key::ArrowDown if any && alt => { e.prevent_default(); resize(0.0, step) }
        Key::ArrowLeft if any => { e.prevent_default(); nudge(-step, 0.0) }
        Key::ArrowRight if any => { e.prevent_default(); nudge(step, 0.0) }
        Key::ArrowUp if any => { e.prevent_default(); nudge(0.0, -step) }
        Key::ArrowDown if any => { e.prevent_default(); nudge(0.0, step) }
        Key::Escape => {
            bend.set(None);
            doc.select(vec![]);
        }
        _ if plain("h") && any => { e.prevent_default(); tools::flip_selection(doc, true) }
        _ if plain("v") && any => { e.prevent_default(); tools::flip_selection(doc, false) }
        _ if letter("c") => actions::copy(ui, doc),
        _ if letter("x") => { e.prevent_default(); actions::cut(ui, doc) }
        _ if letter("v") => { e.prevent_default(); actions::paste(ui, doc) }
        _ if letter("d") => { e.prevent_default(); actions::duplicate(doc) }
        _ if letter("a") => { e.prevent_default(); actions::select_all(doc) }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> Id {
        Id::try_from(format!("00000000-0000-4000-8000-{n:012}")).unwrap()
    }

    #[test]
    fn pressing_selects_toggles_or_keeps() {
        let (a, b) = (id(1), id(2));
        assert_eq!(select_on_press(&[], &a, false), vec![a.clone()]);
        // Pressing a member of a multi-selection keeps it, so it can be dragged.
        assert_eq!(select_on_press(&[a.clone(), b.clone()], &a, false), vec![a.clone(), b.clone()]);
        assert_eq!(select_on_press(std::slice::from_ref(&a), &b, false), vec![b.clone()]);
        // Additive presses toggle.
        assert_eq!(select_on_press(std::slice::from_ref(&a), &b, true), vec![a.clone(), b.clone()]);
        assert_eq!(select_on_press(&[a.clone(), b.clone()], &a, true), vec![b]);
    }

    #[test]
    fn the_stage_fits_the_canvas() {
        let s = StageSize { width: 1280, height: 720 };
        assert!((fit_scale(1280.0, 720.0, s) - 1.0).abs() < 1e-9);
        assert_eq!(fit_scale(0.0, 0.0, s), MIN_ZOOM);
    }

    #[test]
    fn guides_are_hairlines_on_the_stage() {
        let g = Guide { vertical: true, at: 100.0, from: 10.0, to: 60.0 };
        assert!(guide_style(&g, 1.0).contains("left:99.5px;top:10px;width:1px;height:50px"));
        let h = Guide { vertical: false, at: 50.0, from: 0.0, to: 200.0 };
        assert!(guide_style(&h, 2.0).contains("top:49.75px;width:200px;height:0.5px"));
        assert_eq!(grid_style(None, 1.0), "");
        assert!(grid_style(Some(20.0), 1.0).contains("background-size:20px 20px"));
    }
}
