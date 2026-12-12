//! Dioxus components that draw a slide. They hold no course logic: the
//! engine decides what is visible and in which state, and these paint it
//! and report learner actions back through [`Env::emit`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dioxus::prelude::*;
use scormcraft_core::schema::{
    BackgroundLayer, Block, BlockKind, Course, Localized, QuestionKind, ScalarValue, Slide, SlideKind, SlideLayer, TriggerEvent,
};
use scormcraft_core::schema::expand::{drop_instances, Expansion};
use scormcraft_core::limits::{MAX_EXPANDED_BLOCKS, MAX_SLIDE_BLOCKS};
use scormcraft_core::{Id, MediaSrc};

use crate::css::{self, Assets, BaseUrl};
use crate::flow::FlowParent;
use crate::{motion, states, theme};

mod captions;
mod content;
pub(crate) mod video;

pub use captions::Captions;
pub use content::EMBED_CSP;
use content::BlockContent;

/// Lay flow slides out for a phone held upright (see [`crate::flow`]),
/// `width` stage pixels wide and at least `min_height` tall. Provided by
/// the player, or the studio's phone view, around a [`Stage`]; without it
/// the slide keeps the stage's size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reflow {
    pub width: f64,
    pub min_height: f64,
}

/// Where each block of the incoming slide was on the slide before, for the
/// Morph transition: the player provides it around the incoming slide, and
/// each block named here moves from there to its own place.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MorphFrom {
    pub blocks: BTreeMap<Id, MorphDelta>,
    pub duration_ms: f64,
}

/// How a block's box on the slide before differs from its own: the move
/// between their centres, in stage px, and the change in size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphDelta {
    pub dx: f64,
    pub dy: f64,
    pub sx: f64,
    pub sy: f64,
}

impl MorphDelta {
    /// CSS that starts the block on its old box and animates it home, with
    /// the `translate` and `scale` properties so the block's own transform
    /// (rotation, flips, effects) is left alone. `scormcraft-morph` is in the
    /// player's stylesheet.
    pub fn css(&self, duration_ms: f64) -> String {
        format!(
            "--pd-mx:{:.1}px;--pd-my:{:.1}px;--pd-msx:{:.4};--pd-msy:{:.4};animation:scormcraft-morph {duration_ms:.0}ms ease-in-out both;",
            self.dx, self.dy, self.sx, self.sy
        )
    }
}

/// Whether the slide being drawn is reflowed.
pub(crate) fn reflowing() -> bool {
    try_consume_context::<Reflow>().is_some()
}

/// Something the learner did to a block.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockEvent {
    Click(Id),
    /// The pointer entered the block.
    Hover(Id),
    /// The pointer left the block.
    Leave(Id),
    /// The pointer was pressed on the block.
    Down(Id),
    /// The pointer was released on the block.
    Up(Id),
    MediaEnded(Id),
    /// The learner closed a layer with its built-in close button.
    CloseLayer(Id),
    /// The learner dragged `source` and let go over `target`.
    Drop { source: Id, target: Id },
    Input { variable: Id, value: ScalarValue },
}

/// What the engine says about the current moment, for painting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub slide_ms: f64,
    pub layer_ms: BTreeMap<Id, f64>,
    pub states: BTreeMap<Id, String>,
    pub classes: BTreeMap<Id, BTreeSet<String>>,
    pub layers: Vec<Id>,
    /// What `%Name%` in text stands for while the course plays (see
    /// [`html::with_values`]); empty in the studio, which shows it as typed.
    pub values: BTreeMap<String, String>,
    /// In editing mode, show the slide as it looks at `slide_ms` (timeline
    /// windows and animation frames) instead of every block at rest. The
    /// studio sets it while the timeline's playhead is being scrubbed.
    pub timed: bool,
    /// The player's clock for triggered motion paths, in ms, and the runs
    /// started on it.
    pub path_ms: f64,
    pub path_runs: BTreeMap<Id, scormcraft_core::schema::PathRun>,
}

/// A block shown in one of its states while authoring, whatever state it is
/// really in. The studio provides it as a context above the canvas; it only
/// takes effect in editing mode.
#[derive(Clone, Copy)]
pub struct StatePreview(pub Signal<Option<(Id, String)>>);

/// Provided by a player whose learner asked for reduced motion: blocks fade
/// instead of moving (see [`motion::frame_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReducedMotion(pub bool);

impl StatePreview {
    fn state_of(&self, block: &Id) -> Option<String> {
        self.0.read().as_ref().filter(|(id, _)| id == block).map(|(_, state)| state.clone())
    }
}

/// Rendering context, provided once by the host app.
#[derive(Clone)]
pub struct Env {
    /// The course being shown. The player sets it once; the studio updates
    /// it on every edit, which repaints the canvas.
    pub course: Signal<Arc<Course>>,
    pub assets: BaseUrl,
    pub locale: String,
    pub view: Signal<View>,
    pub emit: Callback<BlockEvent>,
    /// Studio canvas mode: every block shows regardless of timeline windows
    /// and animations, and media never autoplays.
    pub editing: bool,
}

impl Env {
    pub fn course(&self) -> Arc<Course> {
        self.course.read().clone()
    }

    fn text<const N: usize>(&self, s: &Localized<N>) -> String {
        let course = self.course();
        let fallback = course.metadata.language.as_str();
        s.resolve(&self.locale, fallback).unwrap_or_default().to_owned()
    }

    fn url(&self, src: &MediaSrc) -> String {
        self.assets.url(src)
    }
}

/// The slide canvas at authored size: background, the slide master's
/// blocks, the slide's blocks, then visible layers on top. The host scales
/// it to fit. `children` are drawn over the slide's blocks and under its
/// layers, in its coordinates: the player's inputs for a question placed on
/// the slide.
#[component]
pub fn Stage(slide_id: Id, #[props(default)] children: Element) -> Element {
    let env = use_context::<Env>();
    // What each component expands to, kept for the instances inside it. A
    // component that holds itself, nests too deep or is too big isn't drawn.
    // A host that draws many stages of one course (the studio's slide list)
    // provides the sizes once, so they aren't worked out again for each.
    let course = env.course;
    let shared = try_consume_context::<Memo<Arc<Expansion>>>();
    let own = use_memo(move || {
        if shared.is_some() {
            return Arc::new(Expansion::default());
        }
        Arc::new(Expansion::of(&course.read()))
    });
    let sizes = shared.unwrap_or(own);
    use_context_provider(move || sizes);
    let Some(mut slide) = env.course().slides().find(|s| s.id() == &slide_id).cloned() else {
        return rsx! { div { "Slide not found" } };
    };
    // A master lends the slide its background, when the slide has none, and
    // draws its blocks (a logo, a footer) behind the slide's own.
    let mut master = slide.base.slide_master_id.as_ref().and_then(|m| env.course().slide_masters.iter().find(|x| &x.id == m).cloned());
    // A slide that expands past the budget (an older course, a hand-edited
    // file) is drawn without its component instances.
    {
        let sizes = sizes.read();
        // A master that is over its own cap isn't drawn at all.
        if let Some(m) = &mut master {
            if sizes.blocks_size(&m.blocks) > MAX_SLIDE_BLOCKS as u64 {
                m.blocks.clear();
            }
        }
        let layer_blocks = slide.base.layers.iter().map(|l| sizes.blocks_size(&l.blocks)).sum::<u64>();
        let total = sizes
            .blocks_size(&slide.base.blocks)
            .saturating_add(layer_blocks)
            .saturating_add(master.as_ref().map_or(0, |m| sizes.blocks_size(&m.blocks)));
        if total > MAX_EXPANDED_BLOCKS as u64 {
            drop_instances(&mut slide.base.blocks);
            slide.base.layers.iter_mut().for_each(|l| drop_instances(&mut l.blocks));
            if let Some(m) = &mut master {
                drop_instances(&mut m.blocks);
            }
        }
    }
    if let Some(m) = &master {
        if slide.base.background.is_none() && slide.base.background_stack.is_none() {
            slide.base.background = m.background.clone();
        }
    }
    let size = env.course().stage_size;
    let view = env.view.read();
    let t = view.slide_ms;
    let layers: Vec<SlideLayer> =
        view.layers.iter().filter_map(|id| slide.base.layers.iter().find(|l| &l.id == id).cloned()).collect();
    drop(view);
    let hide_base = layers.iter().any(|l| l.hide_base_objects);
    // A question placed on the slide is drawn over its blocks.
    let placed = matches!(&slide.kind, SlideKind::Quiz { question } if question.base.placement.is_some());
    // Above every block of the slide's own.
    let top = slide.base.blocks.iter().map(|b| b.base.layer_order).max().unwrap_or(0) + 1;
    let block_base = layers.iter().any(|l| l.prevent_base_interaction || l.is_dialog);
    // The author's focus ring, for the player's stylesheet to draw.
    let focus = env
        .course()
        .a11y
        .as_ref()
        .map(|a| format!("--scormcraft-focus-color:{};--scormcraft-focus-width:{}px;", a.focus_indicator_color, a.focus_indicator_width))
        .unwrap_or_default();

    let vars = theme::theme_vars(&env.course());
    let faces = theme::font_face_css(&env.course(), &env.assets);
    // Reflowed, the stage is a phone's width and grows with the slide.
    let reflow = try_consume_context::<Reflow>();
    let (geometry, blocks_box) = match reflow {
        Some(r) => (format!("width:{}px;min-height:{}px;", r.width, r.min_height), "position:relative;min-height:inherit;display:flex;flex-direction:column;"),
        None => (format!("width:{}px;height:{}px;", size.width, size.height), "position:absolute;inset:0;"),
    };

    rsx! {
        div {
            class: "scormcraft-stage",
            // The studio paints the stage as a picture to select blocks on: none of
            // its buttons and inputs are for the keyboard.
            "inert": env.editing.then_some("true"),
            style: "position:relative;overflow:hidden;{geometry}background:{env.course().theme.colors.background};{vars}{focus}",
            style { dangerous_inner_html: STAGE_CSS }
            if !faces.is_empty() {
                style { dangerous_inner_html: "{faces}" }
            }
            Background { slide: slide.clone() }
            // Not reflowed: a phone's column has no room for a frame.
            if let (Some(m), None, false) = (&master, reflow, hide_base) {
                div { class: "scormcraft-master", style: "position:absolute;inset:0;pointer-events:none;",
                    for block in m.blocks.iter() {
                        BlockView { key: "{block.id()}", block: block.clone(), t_ms: t, timeline: None }
                    }
                }
            }
            if !hide_base {
                div {
                    style: if block_base { "{blocks_box}pointer-events:none;" } else { "{blocks_box}" },
                    for block in slide.base.blocks.iter() {
                        BlockView { key: "{block.id()}", block: block.clone(), t_ms: t, timeline: slide.base.timeline.clone() }
                    }
                }
                // The player asks a placed question with its own inputs;
                // the studio shows where they go.
                if reflow.is_none() && placed {
                    div { style: "position:absolute;inset:0;pointer-events:none;z-index:{top};",
                        if env.editing {
                            PlacedChoices { slide: slide.clone() }
                        }
                        {children}
                    }
                }
            }
            for layer in layers {
                LayerView { key: "{layer.id}", layer: layer.clone(), above: top }
            }
        }
    }
}

/// A question placed on its slide, drawn as it looks before an answer: a
/// mark and the words of each choice, in its box.
#[component]
fn PlacedChoices(slide: Slide) -> Element {
    let env = use_context::<Env>();
    let SlideKind::Quiz { question } = &slide.kind else { return rsx! {} };
    let (QuestionKind::MultipleChoice { choices, allow_multiple }, Some(place)) = (&question.kind, &question.base.placement) else {
        return rsx! {};
    };
    let font = place.style.as_ref().map(css::font).unwrap_or_default();
    let radius = if *allow_multiple { "3px" } else { "50%" };
    rsx! {
        for (c, b) in choices.iter().zip(place.choices.iter()) {
            div {
                key: "{c.id}",
                style: "position:absolute;left:{b.position.x}px;top:{b.position.y}px;width:{b.size.width}px;height:{b.size.height}px;box-sizing:border-box;display:flex;align-items:center;gap:12px;padding:0 8px;{font}",
                span { style: "flex:none;width:18px;height:18px;box-sizing:border-box;border:1px solid rgba(0,0,0,.25);border-radius:{radius};background:#f0f0f0;" }
                span { "{env.text(&c.text)}" }
            }
        }
    }
}

/// Rules every stage needs, wherever it is drawn (studio, player, export).
/// A text's paragraphs keep the space between them, but not the browser's
/// 1em above the first and below the last: a text box sized to its words
/// (flow `hug`) would otherwise be two lines taller than they are.
pub const STAGE_CSS: &str = ".scormcraft-block-text :is(p,ul,ol,h1,h2,h3,h4,h5,h6,blockquote,pre):first-child{margin-top:0}\
.scormcraft-block-text :is(p,ul,ol,h1,h2,h3,h4,h5,h6,blockquote,pre):last-child{margin-bottom:0}";

#[component]
fn Background(slide: Slide) -> Element {
    let env = use_context::<Env>();
    let theme_stack = env.course().theme.background_stack.clone();
    let own = slide.base.background_stack.clone();
    // A slide stack replaces the theme's unless it says to layer over it.
    let mut layers: Vec<BackgroundLayer> = Vec::new();
    match &own {
        Some(s) if s.mode == scormcraft_core::schema::StackMode::Over => {
            layers.extend(theme_stack.iter().flat_map(|t| t.layers.clone()));
            layers.extend(s.layers.clone());
        }
        Some(s) => layers.extend(s.layers.clone()),
        None => {
            if let Some(bg) = &slide.base.background {
                if let Some(c) = &bg.color {
                    layers.push(BackgroundLayer::Color { value: c.clone(), common: Default::default() });
                }
                if let Some(img) = &bg.image {
                    layers.push(BackgroundLayer::Image {
                        src: img.clone(),
                        fit: match bg.fit {
                            scormcraft_core::schema::BackgroundFit::Cover => scormcraft_core::schema::ImageFit::Cover,
                            scormcraft_core::schema::BackgroundFit::Contain => scormcraft_core::schema::ImageFit::Contain,
                            scormcraft_core::schema::BackgroundFit::Fill => scormcraft_core::schema::ImageFit::Fill,
                        },
                        position: "center".into(),
                        scale: 1.0,
                        common: Default::default(),
                    });
                }
            } else {
                layers.extend(theme_stack.iter().flat_map(|t| t.layers.clone()));
            }
        }
    }
    rsx! {
        for (i, layer) in layers.iter().enumerate() {
            if let Some(style) = background_layer_css(layer, &env.assets) {
                div { key: "{i}", style: "position:absolute;inset:0;pointer-events:none;{style}" }
            }
        }
    }
}

fn background_layer_css(layer: &BackgroundLayer, assets: &BaseUrl) -> Option<String> {
    let (paint, common) = match layer {
        BackgroundLayer::Color { value, common } => (value.to_string(), common),
        BackgroundLayer::Gradient { fill, common } => (css::fill(fill, assets)?, common),
        BackgroundLayer::Image { src, fit, position, scale, common } => {
            let fill = scormcraft_core::schema::Fill::Image { src: src.clone(), fit: *fit, position: position.clone() };
            let paint = css::fill(&fill, assets)?;
            let zoom = if (*scale - 1.0).abs() > f64::EPSILON { format!("transform:scale({scale});") } else { String::new() };
            return common.visible.then(|| {
                format!("background:{paint};opacity:{};mix-blend-mode:{};{zoom}", common.opacity, css::blend(common.blend_mode))
            });
        }
        // Pattern and decoration presets need the preset library (not yet ported).
        BackgroundLayer::Pattern { .. } | BackgroundLayer::Decoration { .. } => return None,
    };
    common
        .visible
        .then(|| format!("background:{paint};opacity:{};mix-blend-mode:{};", common.opacity, css::blend(common.blend_mode)))
}

#[component]
fn LayerView(
    layer: SlideLayer,
    /// A stacking position over every object of the slide: without one, a
    /// layer's objects mix with the slide's by their own order.
    above: u32,
) -> Element {
    let env = use_context::<Env>();
    let size = env.course().stage_size;
    let t = env.view.read().layer_ms.get(&layer.id).copied().unwrap_or(0.0);
    let w = layer.width_pct.unwrap_or(100.0);
    let h = layer.height_pct.unwrap_or(100.0);
    let (left, top) = match layer.anchor {
        Some(scormcraft_core::schema::Anchor::TopRight) => (100.0 - w, 0.0),
        Some(scormcraft_core::schema::Anchor::BottomLeft) => (0.0, 100.0 - h),
        Some(scormcraft_core::schema::Anchor::BottomRight) => (100.0 - w, 100.0 - h),
        Some(scormcraft_core::schema::Anchor::Center) => ((100.0 - w) / 2.0, (100.0 - h) / 2.0),
        _ => (0.0, 0.0),
    };
    // A dialog gets a close button, unless the course already closes it.
    let closable = layer.is_dialog && !closes_layer(&env.course(), &layer.id);
    let close_id = layer.id.clone();
    let dialog_look = if layer.is_dialog { "border-radius:8px;box-shadow:0 24px 64px rgba(15,20,30,0.35);" } else { "" };
    // The layer's own boxes cover the stage but are not there to the pointer:
    // only its objects are, so the slide's objects beneath can still be used.
    let passes = !layer.is_dialog && !layer.prevent_base_interaction && !env.editing;
    let through = if passes { "pointer-events:none;" } else { "" };
    let (outer, inner) = layer_boxes(&layer, size.width as f64, size.height as f64, (left, top, w, h), try_consume_context::<Reflow>());
    rsx! {
        if layer.is_dialog {
            div { class: "scormcraft-layer-scrim", style: "position:absolute;inset:0;background:rgba(15,20,30,0.5);z-index:{above};" }
        }
        div {
            class: "scormcraft-layer",
            "data-layer": "{layer.id}",
            role: if layer.is_dialog { "dialog" } else { "group" },
            "aria-modal": if layer.is_dialog { Some("true") } else { None },
            "aria-label": "{layer.name}",
            tabindex: "-1",
            style: "{outer}outline:none;z-index:{above};{dialog_look}{through}",
            div {
                class: if passes { "scormcraft-layer-pass" },
                style: "{inner}",
                for block in layer.blocks.iter() {
                    BlockView { key: "{block.id()}", block: block.clone(), t_ms: t, timeline: layer.timeline.clone() }
                }
            }
            if closable {
                button {
                    r#type: "button",
                    class: "scormcraft-layer-close",
                    "aria-label": "Close",
                    style: "position:absolute;top:12px;right:12px;width:44px;height:44px;border:1px solid #D5DBE4;border-radius:6px;background:#fff;color:#152033;display:flex;align-items:center;justify-content:center;cursor:pointer;",
                    onclick: move |e| {
                        e.stop_propagation();
                        env.emit.call(BlockEvent::CloseLayer(close_id.clone()));
                    },
                    svg { width: "20", height: "20", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2.2", stroke_linecap: "round", "aria-hidden": "true",
                        path { d: "M6 6l12 12M18 6L6 18" }
                    }
                }
            }
        }
    }
}

/// The CSS of a layer's box and of the box its blocks are laid out in.
/// `place` is the layer's left, top, width and height, in percent of the stage.
///
/// On the stage, layer blocks use slide coordinates, so the inner box is the
/// stage offset back to the layer's corner. On a page reflowed for a phone
/// (decision 0004), a layer with a flow root reflows like the slide; any
/// other layer is drawn at the page's width, scaled down whole, at the top of
/// the page, so nothing on it is cut off past the phone's edge. Showing a
/// layer focuses it, which scrolls it into view.
fn layer_boxes(layer: &SlideLayer, stage_w: f64, stage_h: f64, place: (f64, f64, f64, f64), reflow: Option<Reflow>) -> (String, String) {
    let (left, top, w, h) = place;
    let (lx, ty) = (left / 100.0 * stage_w, top / 100.0 * stage_h);
    match reflow {
        Some(_) if layer.blocks.iter().any(crate::flow::is_reflow_root) => (
            "position:absolute;left:0;top:0;width:100%;min-height:100%;".to_owned(),
            "position:relative;min-height:inherit;display:flex;flex-direction:column;".to_owned(),
        ),
        Some(r) => {
            let s = r.width / stage_w;
            (
                format!("position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;overflow:hidden;", lx * s, ty * s, w / 100.0 * stage_w * s, h / 100.0 * stage_h * s),
                format!("position:absolute;left:{}px;top:{}px;width:{stage_w}px;height:{stage_h}px;transform:scale({s});transform-origin:0 0;", -lx * s, -ty * s),
            )
        }
        None => (
            format!("position:absolute;left:{left}%;top:{top}%;width:{w}%;height:{h}%;overflow:hidden;"),
            format!("position:absolute;left:{}px;top:{}px;width:{stage_w}px;height:{stage_h}px;", -lx, -ty),
        ),
    }
}

/// Whether a trigger anywhere hides or toggles `layer`, so the author has
/// made a way to close it.
fn closes_layer(course: &Course, layer: &Id) -> bool {
    use scormcraft_core::schema::TriggerAction;
    course.slides().flat_map(|s| s.base.triggers.iter()).any(|t| {
        t.enabled && t.actions.iter().any(|a| matches!(a, TriggerAction::HideLayer { layer_id } | TriggerAction::ToggleLayer { layer_id } if layer_id == layer))
    })
}

/// One block: its box (geometry, paint, animation frame) and its content.
#[component]
pub fn BlockView(
    block: Block,
    t_ms: f64,
    timeline: Option<scormcraft_core::schema::Timeline>,
    /// The flow container this block sits in, if any.
    flow_parent: Option<FlowParent>,
) -> Element {
    let env = use_context::<Env>();
    // A drag in progress: where it started (client px), the stage's scale,
    // and how far it has moved (stage px).
    let mut drag = use_signal(|| None::<Drag>);
    // The click a browser sends after a drag isn't a click.
    let mut after_drag = use_signal(|| false);
    // The style properties this block set the last time it was drawn.
    let set_before = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(BTreeSet::<String>::new())));
    let view = env.view.read();
    let state = view.states.get(block.id()).cloned().unwrap_or_else(|| block.base.initial_state.clone());
    let preview = env.editing.then(try_consume_context::<StatePreview>).flatten();
    let classes = view.classes.get(block.id()).map(|c| c.iter().cloned().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let at_rest = env.editing && !view.timed;
    let (path_ms, path_runs) = if block.base.motion_paths.iter().any(|m| m.on_trigger) {
        (view.path_ms, view.path_runs.clone())
    } else {
        (0.0, BTreeMap::new())
    };
    drop(view);
    // The studio can show a block in one of its states while it is being edited.
    let state = preview.and_then(|p| p.state_of(block.id())).unwrap_or(state);
    // The block as it looks in its state: the state's overrides applied.
    let block = states::resolve(&block, &state, &env.locale).into_owned();
    if !at_rest && !motion::block_visible(&block, &state, t_ms) {
        return rsx! {};
    }
    let reduced = try_consume_context::<ReducedMotion>().is_some_and(|r| r.0);
    let frame = if at_rest { motion::Frame::default() } else { motion::frame_runs(&block, timeline.as_ref(), t_ms, reduced, path_ms, &path_runs) };
    // Theme colours as values: Dioxus drops a shorthand written with a
    // variable when it updates the style (see `theme::resolve_colors`).
    let mut style = theme::resolve_colors(&css::block_box_in(&block, &env.assets, flow_parent, reflowing()), &env.course());
    // Reflowed, a free block from the stage's top to its bottom (an edge
    // bar, a side panel) runs the length of the page, however long it grows.
    if reflowing() && flow_parent.is_none() && !crate::flow::is_reflow_root(&block) {
        let stage = env.course().stage_size.height as f64;
        let b = &block.base;
        if b.position.y <= 0.5 && b.position.y + b.size.height >= stage - 0.5 {
            style.push_str("height:auto;bottom:0;");
        }
    }
    if env.editing && !block.base.visible {
        // Hidden blocks stay visible, faintly, so authors can select them.
        style.push_str("opacity:0.35;");
    }
    if let Some(o) = frame.opacity {
        style.push_str(&format!("opacity:{:.3};", o * block.base.opacity));
    }
    let mut transform = css::base_transform(&block.base);
    transform.extend(frame.transform.iter().cloned());
    if !frame.transform.is_empty() {
        style.push_str(&format!("transform:{};", transform.join(" ")));
    }
    if let Some(f) = &frame.filter {
        style.push_str(&format!("filter:{f};"));
    }
    // Typewriter types text out; anything else wipes on in steps.
    let has_text = matches!(block.kind, BlockKind::Text { .. });
    let typed = frame.typed.filter(|_| has_text);
    if let Some(c) = frame.clip.clone().or_else(|| frame.typed_clip().filter(|_| !has_text)) {
        style.push_str(&format!("clip-path:{c};"));
    }
    if state == "disabled" {
        style.push_str("pointer-events:none;filter:grayscale(0.6);opacity:0.6;");
    }
    if let Some(m) = try_consume_context::<MorphFrom>() {
        if let Some(d) = m.blocks.get(block.id()) {
            style.push_str(&d.css(m.duration_ms));
        }
    }
    let id = block.id().clone();
    // A block a drag-drop trigger starts from can be picked up and dropped.
    let draggable = !env.editing && state != "disabled" && is_drag_source(&env.course(), &id);
    if draggable {
        style.push_str("cursor:grab;touch-action:none;");
    }
    if let Some(d) = drag() {
        // It follows the pointer, above everything, and lets the pointer see
        // what is under it.
        transform.push(format!("translate({:.1}px,{:.1}px)", d.dx, d.dy));
        style.push_str(&format!("transform:{};z-index:1000;pointer-events:none;cursor:grabbing;", transform.join(" ")));
    }
    // Dioxus keeps an inline style property that a new style leaves out (its
    // interpreter restores it), so one this block set last time and doesn't
    // now is set back to neutral: a block leaving the disabled state would
    // otherwise stay greyed and unclickable, a hover colour would stick.
    let now = css::property_names(&style);
    for p in set_before.borrow().difference(&now) {
        style.push_str(&format!("{p}:{};", css::neutral(p)));
    }
    *set_before.borrow_mut() = now;
    let (click_id, hover_id, leave_id, down_id, up_id) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let a11y = block.base.a11y.clone().unwrap_or_default();
    let label = a11y.alt_text.as_ref().map(|t| env.text(t)).or(a11y.aria_label.clone());
    // A block with a click trigger that is not a control already (text, an
    // image, a shape) is a button to the keyboard: it takes Tab, and Enter or
    // Space is a click.
    let keyboard = !env.editing && !a11y.decorative && !is_control(&block.kind) && has_click_trigger(&env.course(), &id);
    let anywhere = matches!(block.kind, BlockKind::Hotspot { .. }) && block.base.name.as_deref() == Some("Click anywhere");
    let role = a11y.role.clone().or(keyboard.then(|| "button".to_owned()));
    let label = label.or_else(|| keyboard.then(|| unnamed(&block)).flatten());
    let key_id = id.clone();
    // Decorative blocks leave the focus order; a disabled block can't be used.
    let inert = !env.editing && (a11y.decorative || state == "disabled");

    rsx! {
        div {
            class: "scormcraft-block scormcraft-block-{block.kind.type_name()} state-{state} {classes}",
            "data-anywhere": anywhere.then_some("true"),
            "data-id": "{id}",
            style: "{style}",
            "aria-hidden": if a11y.decorative { "true" } else { "false" },
            "aria-label": label,
            "inert": inert.then_some("true"),
            tabindex: keyboard.then_some("0"),
            role,
            onkeydown: move |e| {
                // Enter and Space are the focused control's, not a key press.
                let activates = matches!(e.key(), Key::Enter) || matches!(e.key(), Key::Character(ref c) if c == " ");
                if !activates {
                    return;
                }
                e.stop_propagation();
                if keyboard {
                    e.prevent_default();
                    env.emit.call(BlockEvent::Click(key_id.clone()));
                }
            },
            onclick: move |e| {
                e.stop_propagation();
                if *after_drag.peek() {
                    after_drag.set(false);
                    return;
                }
                env.emit.call(BlockEvent::Click(click_id.clone()));
            },
            onpointerdown: {
                let id = id.clone();
                let width = block.base.size.width;
                move |e: PointerEvent| {
                    if !draggable {
                        return;
                    }
                    e.stop_propagation();
                    let p = e.client_coordinates();
                    let scale = rendered_width(&id).map_or(1.0, |w| w / width.max(1.0));
                    capture_pointer(&id, e.data().pointer_id());
                    drag.set(Some(Drag { x: p.x, y: p.y, scale, dx: 0.0, dy: 0.0, moved: false }));
                    // In the Mac app the width comes from the window, a moment later.
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let id = id.clone();
                        spawn(async move {
                            if let Some(w) = crate::native::blocks::rendered_width(&id).await {
                                let now = *drag.peek();
                                if let Some(mut d) = now {
                                    d.scale = w / width.max(1.0);
                                    drag.set(Some(d));
                                }
                            }
                        });
                    }
                }
            },
            onpointermove: move |e: PointerEvent| {
                let Some(mut d) = *drag.peek() else { return };
                let p = e.client_coordinates();
                d.dx = (p.x - d.x) / d.scale;
                d.dy = (p.y - d.y) / d.scale;
                d.moved |= d.dx.abs() + d.dy.abs() > 4.0;
                drag.set(Some(d));
            },
            onpointerup: {
                let id = id.clone();
                move |e: PointerEvent| {
                    let Some(d) = *drag.peek() else { return };
                    if d.moved {
                        let p = e.client_coordinates();
                        #[cfg(target_arch = "wasm32")]
                        if let Some(target) = block_at(p.x, p.y).filter(|t| t != &id) {
                            env.emit.call(BlockEvent::Drop { source: id.clone(), target });
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let (id, emit) = (id.clone(), env.emit);
                            spawn(async move {
                                if let Some(target) = crate::native::blocks::block_at(p.x, p.y).await.filter(|t| t != &id) {
                                    emit.call(BlockEvent::Drop { source: id, target });
                                }
                            });
                        }
                    }
                    // Back to its place either way; a trigger moves it if it
                    // should.
                    after_drag.set(d.moved);
                    drag.set(None);
                }
            },
            onmouseenter: move |_| env.emit.call(BlockEvent::Hover(hover_id.clone())),
            onmouseleave: move |_| env.emit.call(BlockEvent::Leave(leave_id.clone())),
            onmousedown: move |_| env.emit.call(BlockEvent::Down(down_id.clone())),
            onmouseup: move |_| env.emit.call(BlockEvent::Up(up_id.clone())),
            BlockContent { block: block.clone(), t_ms, typed }
        }
    }
}

/// Blocks that are controls themselves: they take Tab and Enter or Space
/// without help.
fn is_control(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Button { .. }
            | BlockKind::Hotspot { .. }
            | BlockKind::Marker { .. }
            | BlockKind::Slider { .. }
            | BlockKind::Dial { .. }
            | BlockKind::Video { .. }
            | BlockKind::Audio { .. }
            | BlockKind::Embed { .. }
    )
}

/// A drag of a block: where it started (client px), the stage's scale, and
/// how far it has moved (stage px).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    x: f64,
    y: f64,
    scale: f64,
    dx: f64,
    dy: f64,
    moved: bool,
}

/// Whether an enabled drag-drop trigger starts from `id`.
fn is_drag_source(course: &Course, id: &Id) -> bool {
    course.slides().flat_map(|s| s.base.triggers.iter()).any(|t| {
        t.enabled && matches!(&t.event, TriggerEvent::DragDrop { source_id, .. } if source_id == id)
    })
}

#[cfg(target_arch = "wasm32")]
fn block_element(id: &Id) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.query_selector(&format!("[data-id=\"{id}\"]")).ok()?
}

/// A block's width on screen, in client px.
#[cfg(target_arch = "wasm32")]
fn rendered_width(id: &Id) -> Option<f64> {
    Some(block_element(id)?.get_bounding_client_rect().width())
}

#[cfg(target_arch = "wasm32")]
fn capture_pointer(id: &Id, pointer: i32) {
    if let Some(el) = block_element(id) {
        let _ = el.set_pointer_capture(pointer);
    }
}

/// The block under a point on screen.
#[cfg(target_arch = "wasm32")]
fn block_at(x: f64, y: f64) -> Option<Id> {
    let doc = web_sys::window()?.document()?;
    let hit = doc.element_from_point(x as f32, y as f32)?;
    let block = hit.closest("[data-id]").ok()??;
    Id::try_from(block.get_attribute("data-id")?).ok()
}

// Off the web the width arrives later and the drop target is found
// asynchronously (see the pointer handlers); the capture is the window's.
#[cfg(not(target_arch = "wasm32"))]
fn rendered_width(_: &Id) -> Option<f64> {
    None
}
#[cfg(not(target_arch = "wasm32"))]
fn capture_pointer(id: &Id, pointer: i32) {
    crate::native::blocks::capture_pointer(id, pointer);
}

/// Whether an enabled trigger on the course waits for a click on `id`.
fn has_click_trigger(course: &Course, id: &Id) -> bool {
    course.slides().flat_map(|s| s.base.triggers.iter()).any(|t| {
        t.enabled && matches!(&t.event, TriggerEvent::Click { target_id } if target_id == id)
    })
}

/// A name for a clickable block that has no text of its own to be named by.
fn unnamed(block: &Block) -> Option<String> {
    match block.kind {
        BlockKind::Text { .. } | BlockKind::Image { .. } => None,
        _ => Some(block.base.name.clone().unwrap_or_else(|| format!("Clickable {}", block.kind.type_name().replace('-', " ")))),
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;
    use serde_json::json;

    fn layer(blocks: serde_json::Value) -> SlideLayer {
        serde_json::from_value(json!({ "id": "00000001-0000-4000-8000-000000000000", "name": "Feedback", "blocks": blocks })).unwrap()
    }

    fn text_at(x: f64) -> serde_json::Value {
        json!({ "id": "00000002-0000-4000-8000-000000000000", "type": "text", "content": { "en": "Well done" },
                "position": { "x": x, "y": 500 }, "size": { "width": 400, "height": 60 } })
    }

    const PHONE: Option<Reflow> = Some(Reflow { width: 480.0, min_height: 900.0 });

    #[test]
    fn on_the_stage_layer_blocks_keep_slide_coordinates() {
        let (outer, inner) = layer_boxes(&layer(json!([text_at(700.0)])), 1280.0, 720.0, (50.0, 0.0, 50.0, 100.0), None);
        assert!(outer.contains("left:50%;") && outer.contains("width:50%;"), "{outer}");
        assert!(inner.contains("left:-640px;") && inner.contains("width:1280px;") && !inner.contains("scale"), "{inner}");
    }

    #[test]
    fn on_a_phone_a_free_layer_is_scaled_to_the_page_width_so_nothing_is_cut_off() {
        let (outer, inner) = layer_boxes(&layer(json!([text_at(700.0)])), 1280.0, 720.0, (0.0, 0.0, 100.0, 100.0), PHONE);
        // 1280 by 720 drawn 480 wide: 0.375 of its size.
        assert!(outer.contains("width:480px;height:270px;"), "{outer}");
        assert!(inner.contains("width:1280px;height:720px;transform:scale(0.375)"), "{inner}");
    }

    #[test]
    fn on_a_phone_a_layer_with_a_flow_root_reflows_like_the_slide() {
        let root = json!({ "id": "00000003-0000-4000-8000-000000000000", "type": "container", "layout": "column",
                           "position": { "x": 0, "y": 0 }, "size": { "width": 1280, "height": 720 }, "children": [] });
        let (outer, inner) = layer_boxes(&layer(json!([root])), 1280.0, 720.0, (0.0, 0.0, 100.0, 100.0), PHONE);
        assert!(outer.contains("width:100%;min-height:100%;") && !outer.contains("overflow:hidden"), "{outer}");
        assert!(inner.contains("display:flex;flex-direction:column;"), "{inner}");
    }
}
