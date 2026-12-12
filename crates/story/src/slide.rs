//! One Storyline slide into a SCORMCraft slide.

use scormcraft_core::schema::{
    AdvanceBehavior, Background, Easing, LayerRevisit, LayoutMode, Slide, SlideBase, SlideKind, SlideLayer, SlideNavigation, SlideRevisit,
    SlideTransition, Timeline, TimelineEntry, TransitionType, MAX_TIMELINE_SEC, BlockChoice, FreeformInteraction, Trigger, TriggerAction, TriggerEvent,
};
use scormcraft_core::{Color, Id};
use roxmltree::Node;

use crate::ctx::{Frame, Layout, Layouts, Owner, Pending, Scope, Shared};
use crate::path;
use crate::question;
use crate::shapes;
use crate::text;
use crate::trigger;
use crate::xml::{attr, child, children, duration_ms, flag, guid, num};

/// Most slide masters a course holds.
const MAX_MASTERS: usize = 50;
/// Most triggers SCORMCraft keeps on one slide.
const MAX_TRIGGERS: usize = 200;
/// Most layers SCORMCraft keeps on one slide.
const MAX_LAYERS: usize = 50;
/// Longest slide SCORMCraft keeps, in ms.
const MAX_SLIDE_MS: f64 = 3_600_000.0;

/// Interaction objects other than the multiple-choice question and the
/// results page, which are the ones understood.
fn other_interaction(tag: &str) -> bool {
    tag.ends_with("Intr") && !matches!(tag, "multiChoiceIntr" | "rsltsIntr")
}

/// Objects of a slide layout that a slide shows: not its placeholders (the
/// slide fills those itself) and not its sounds.
fn layout_objects<'d>(layout: Node<'d, 'd>) -> Vec<Node<'d, 'd>> {
    child(layout, "shapeLst")
        .map(|l| l.children().filter(|c| c.is_element() && !matches!(c.tag_name().name(), "ph" | "btnPh" | "sound" | "aisound")).collect())
        .unwrap_or_default()
}

/// What a layout draws behind the objects built on it: its master's objects
/// when both the object and the layout show them, then its own.
fn behind<'d>(layout: &Layout<'d>, show_master: bool) -> Vec<Node<'d, 'd>> {
    let master = layout.master.filter(|_| show_master && layout.node.attribute("showMasterSp") == Some("true")).map(layout_objects).unwrap_or_default();
    master.into_iter().chain(layout_objects(layout.node)).collect()
}

/// The placeholders under a layout's node, by guid.
pub fn placeholders_of<'d>(node: Node<'d, 'd>) -> std::collections::HashMap<String, Node<'d, 'd>> {
    node.descendants()
        .filter(|n| n.has_tag_name("ph") && n.attribute("g").is_some() && child(*n, "ph").is_some())
        .map(|ph| (ph.attribute("g").unwrap_or_default().to_owned(), ph))
        .collect()
}

/// `layout` is the slide layout the slide is built on, if the file has it:
/// its objects are drawn behind the slide's own, locked, as Storyline shows
/// them. `layouts` are all the file's, for the layers, which are built on
/// layouts (and so master themes) of their own.
pub fn convert<'d>(sh: &mut Shared, root: Node<'d, 'd>, layout: Option<&Layout<'d>>, layouts: &Layouts<'d>, number: usize) -> Option<Slide> {
    let id = sh.slides.get(attr(root, "g")?)?.clone();
    let own = attr(root, "name").map(str::to_owned).or_else(|| attr(root, "g").and_then(|g| sh.slide_names.get(g).cloned()));
    let name = own.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty());
    let name: String = name.unwrap_or_else(|| format!("Slide {number}")).chars().take(scormcraft_core::limits::MAX_NAME).collect();
    let len = child(root, "tmProps").and_then(|t| num(t, "min")).unwrap_or(0.0).max(0.0);
    let shapes: Vec<Node> = child(root, "shapeLst").map(|l| l.children().filter(|c| c.is_element()).collect()).unwrap_or_default();
    let mut layer_nodes: Vec<Node> = child(root, "sldLayerLst").map(|l| children(l, "sldLayer").collect()).unwrap_or_default();
    let feedback: Vec<Node> = child(root, "sldLayerLst").map(|l| children(l, "feedBackLayer").collect()).unwrap_or_default();
    // A pick-one keeps Storyline's own right and wrong screens, buttons and
    // all: they are how the course goes on. (A question slide shows its
    // feedback in the player instead.)
    let shown: Vec<&str> = child(root, "shapeLst")
        .into_iter()
        .flat_map(|l| children(l, "freePickOneIntr"))
        .filter_map(|n| child(n, "intrProps"))
        .flat_map(|p| [guid(p, "corFbG"), guid(p, "incFbG")])
        .flatten()
        .collect();
    layer_nodes.extend(feedback.iter().copied().filter(|l| attr(*l, "g").is_some_and(|g| shown.contains(&g))));

    // A layout's own layers (a "Contact" or "How to" popup its header opens)
    // belong to every slide built on it.
    if let Some(l) = layout {
        layer_nodes.extend(child(l.node, "sldLayerLst").into_iter().flat_map(|list| children(list, "sldLayer")));
    }

    let (previous_slide, next_slide) = attr(root, "g").and_then(|g| sh.neighbours.get(g)).cloned().unwrap_or_default();
    let mut sc = Scope { triggered: path::triggered(root), previous_slide, next_slide, anywhere: Id::with_prefix("hotspot"), ..Scope::default() };
    for l in &layer_nodes {
        if let Some(g) = attr(*l, "g") {
            sc.layers.insert(g.to_owned(), Id::with_prefix("layer"));
        }
    }

    if let Some(l) = layout {
        sc.placeholders = l.placeholders.clone();
    }
    let slide_placeholders = sc.placeholders.clone();

    let mut kind = SlideKind::Content;
    if let Some(intr) = shapes.iter().copied().find(|n| n.tag_name().name() == "multiChoiceIntr") {
        if let Some(b) = question::build(sh, &shapes, intr, &feedback, &name) {
            sc.exclude = b.exclude;
            kind = SlideKind::Quiz { question: b.question };
        }
    } else if let Some(r) = shapes.iter().find(|n| n.tag_name().name() == "rsltsIntr") {
        sc.exclude.extend(r.attribute("g").map(str::to_owned));
        // A Storyline results slide shows the score in its own text
        // (`%Results.ScorePercent%`) and retries with its own buttons, so the
        // player adds nothing to it.
        kind = SlideKind::Results {
            show_score: false,
            show_pass_fail: false,
            passing_score: sh.pass_score.unwrap_or(80.0),
            retry_allowed: false,
            max_retries: 3,
        };
    }
    for n in shapes.iter().filter(|n| other_interaction(n.tag_name().name()) && n.tag_name().name() != "freePickOneIntr") {
        sh.notes.count(format!("{} interactions are not supported; the slide kept its other objects", n.tag_name().name()));
    }

    let frame = Frame { origin: (0.0, 0.0), layer: None, depth: 0, flattened: 0, len_ms: len };
    let mut entries: Vec<TimelineEntry> = Vec::new();
    let mut master_id = None;
    let mut blocks = match layout {
        Some(l) => {
            let show = root.attribute("showMasterSp") != Some("false");
            let (key, mut b) = ((std::ptr::from_ref(l.node.document()) as usize, show), behind(l, show));
            // What the layout only draws, under everything else, is kept
            // once, as a slide master.
            let page = root.document().input_text();
            let (fixed, rest, which) = split_off_decoration(&b, page);
            master_id = master_of(sh, &mut sc, l, (key.0, key.1, which), &fixed, &frame);
            if master_id.is_some() {
                b = rest;
            }
            if sh.spend_layout(key, b.len()) {
                let made = shapes::convert_list(sh, &mut sc, &b, &frame, &mut entries);
                sh.charge_layout(key, made)
            } else {
                Vec::new()
            }
        }
        None => Vec::new(),
    };
    for b in &mut blocks {
        b.base.locked = true;
    }
    let under = blocks.len() as u32;
    let mut own = shapes::convert_list(sh, &mut sc, &shapes, &frame, &mut entries);
    for b in &mut own {
        b.base.layer_order += under;
    }
    blocks.extend(own);
    truncate(sh, &mut blocks, "objects on a slide");

    let mut layers = Vec::new();
    for (i, l) in layer_nodes.iter().enumerate() {
        if layers.len() >= MAX_LAYERS {
            sh.notes.count("layers beyond 50 on a slide were skipped");
            break;
        }
        let Some(layer_id) = attr(*l, "g").and_then(|g| sc.layers.get(g)).cloned() else { continue };
        // A layer is built on a layout of its own, whose master may have another theme.
        let own = attr(*l, "layoutG").and_then(|g| layouts.get(g));
        sc.placeholders = own.map(|o| o.placeholders.clone()).unwrap_or_else(|| slide_placeholders.clone());
        let made = match own.and_then(|o| o.scheme) {
            Some(scheme) => text::with_scheme(Some(scheme), || layer(sh, &mut sc, *l, layer_id, i + 1, own)),
            None => layer(sh, &mut sc, *l, layer_id, i + 1, own),
        };
        layers.push(made);
    }
    path::attach(sh, &mut sc, &mut blocks, &mut layers);

    if let Some(list) = child(root, "trigLst") {
        sc.pending.extend(children(list, "trig").map(|trig| Pending { owner: Owner::Slide, trig }));
    }
    // The layout's own triggers run on every slide built on it ("when the
    // timeline starts, show Q1's dot as correct if Q1 was right"); its
    // objects are on the slide, so what they act on is there too.
    if let Some(list) = layout.and_then(|l| child(l.node, "trigLst")) {
        sc.pending.extend(children(list, "trig").map(|trig| Pending { owner: Owner::Slide, trig }));
    }
    let pending = std::mem::take(&mut sc.pending);
    let mut triggers = Vec::new();
    for p in &pending {
        triggers.extend(trigger::convert(sh, &sc, p));
    }
    triggers.append(&mut sc.extra);
    let mut picks = None;
    for n in shapes.iter().filter(|n| n.tag_name().name() == "freePickOneIntr") {
        match pick_one(&sc, *n) {
            Some((interaction, feedback)) if picks.is_none() => {
                picks = Some(interaction);
                triggers.extend(feedback);
            }
            _ => sh.notes.count("pick-one interactions without two objects to choose from are not supported; the slide kept its other objects"),
        }
    }
    if triggers.len() > MAX_TRIGGERS {
        sh.notes.count("triggers beyond 200 on a slide were skipped");
        triggers.truncate(MAX_TRIGGERS);
    }

    if triggers.iter().any(|t| matches!(&t.event, TriggerEvent::Click { target_id } if *target_id == sc.anywhere)) {
        lay_under(sh, &mut blocks, sc.anywhere.clone());
    }

    let mut base = base(id, name);
    base.slide_master_id = master_id;
    base.blocks = blocks;
    base.freeform_interaction = picks;
    base.layers = layers;
    base.triggers = triggers;
    base.duration = (len > 0.0 && len <= MAX_SLIDE_MS).then_some(len);
    base.timeline = (!entries.is_empty()).then(|| Timeline { duration: len.min(MAX_SLIDE_MS), entries, ..Timeline::default() });
    base.audio = sc.audio.take();
    base.notes = child(root, "note").and_then(|n| n.text()).and_then(text::plain_of).map(|t| t.chars().take(scormcraft_core::limits::MAX_TEXT).collect());
    // The slide's own background, or else the colour its layout paints.
    base.background = own_background(sh, root).or_else(|| {
        attr(root, "layoutG").and_then(|g| sh.backgrounds.get(g)).and_then(|c| Color::try_from(c.as_str()).ok()).map(|color| Background { color: Some(color), ..Background::default() })
    });
    base.transition = child(root, "trans").and_then(transition);
    base.advance_behavior = if root.attribute("advMode") == Some("auto") { AdvanceBehavior::Auto } else { AdvanceBehavior::User };
    base.revisit_behavior = match root.attribute("resetMode") {
        Some("y") => SlideRevisit::Reset,
        Some("n") => SlideRevisit::Resume,
        _ => SlideRevisit::Auto,
    };
    base.show_in_menu = flag(root, "hideToc") != Some(true);
    base.navigation = child(root, "navData").and_then(navigation);
    Some(Slide { base, kind })
}

fn truncate<T>(sh: &mut Shared, list: &mut Vec<T>, what: &str) {
    if list.len() > scormcraft_core::limits::MAX_ITEMS {
        sh.notes.count(format!("{what} beyond {} were skipped", scormcraft_core::limits::MAX_ITEMS));
        list.truncate(scormcraft_core::limits::MAX_ITEMS);
    }
}

fn layer<'d>(sh: &mut Shared, sc: &mut Scope<'d>, node: Node<'d, 'd>, id: Id, number: usize, layout: Option<&Layout<'d>>) -> SlideLayer {
    let name = attr(node, "name").map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty());
    let name: String = name.unwrap_or_else(|| format!("Layer {number}")).chars().take(scormcraft_core::limits::MAX_NAME).collect();
    let len = child(node, "tmProps").and_then(|t| num(t, "min")).unwrap_or(0.0).max(0.0);
    let shapes: Vec<Node> = child(node, "shapeLst").map(|l| l.children().filter(|c| c.is_element()).collect()).unwrap_or_default();
    let frame = Frame { origin: (0.0, 0.0), layer: Some(id.clone()), depth: 0, flattened: 0, len_ms: len };
    let mut entries: Vec<TimelineEntry> = Vec::new();
    let mut blocks = match layout {
        Some(l) => {
            let show = node.attribute("showMasterSp") != Some("false");
            // A feedback screen's panel is on its master, whatever the flags
            // say: without it the message floats over the slide.
            let panel = node.tag_name().name() == "feedBackLayer";
            let b = match l.master.filter(|_| panel) {
                Some(master) => layout_objects(master).into_iter().chain(layout_objects(l.node)).collect(),
                None => behind(l, show),
            };
            let key = (std::ptr::from_ref(l.node.document()) as usize, show || panel);
            if sh.spend_layout(key, b.len()) {
                let mut made = shapes::convert_list(sh, sc, &b, &frame, &mut entries);
                if panel {
                    fit_to_stage(&mut made, node, l.node);
                }
                sh.charge_layout(key, made)
            } else {
                Vec::new()
            }
        }
        None => Vec::new(),
    };
    for b in &mut blocks {
        b.base.locked = true;
    }
    let under = blocks.len() as u32;
    let mut own = shapes::convert_list(sh, sc, &shapes, &frame, &mut entries);
    for b in &mut own {
        b.base.layer_order += under;
    }
    if node.tag_name().name() == "feedBackLayer" {
        keep_off_the_button(&mut own);
    }
    blocks.extend(own);
    truncate(sh, &mut blocks, "objects on a layer");
    if let Some(list) = child(node, "trigLst") {
        sc.pending.extend(children(list, "trig").map(|trig| Pending { owner: Owner::Layer(id.clone(), len), trig }));
    }
    let modal = flag(node, "modal") == Some(true);
    SlideLayer {
        id,
        name,
        blocks,
        visible: false,
        is_dialog: modal,
        prevent_base_interaction: modal,
        hide_base_objects: false,
        // "Hide other slide layers", on by default in Storyline: without it
        // each button's layer piled on the last, their audio playing at once.
        // Every layer in the sample projects says `top="true"` (and
        // `stop="true"`); `top` is read as this option, on unless it says false.
        hide_other_layers: flag(node, "top") != Some(false),
        hide_on_timeline_end: flag(node, "hideEnd") == Some(true),
        pause_base_timeline: flag(node, "pause") == Some(true),
        revisit_behavior: if node.attribute("resetMode") == Some("n") { LayerRevisit::Resume } else { LayerRevisit::Reset },
        width_pct: None,
        height_pct: None,
        anchor: None,
        timeline: (!entries.is_empty()).then(|| Timeline { duration: len.min(MAX_TIMELINE_SEC * 1000.0), entries, ..Timeline::default() }),
    }
}

fn transition(trans: Node) -> Option<SlideTransition> {
    let t = trans.children().find(|c| c.is_element())?;
    let kind = match t.tag_name().name() {
        "fade" => TransitionType::Fade,
        "push" => TransitionType::Push,
        "cover" => TransitionType::Cover,
        "uncover" => TransitionType::Uncover,
        "zoom" => TransitionType::Zoom,
        "flip" => TransitionType::Flip,
        "cube" => TransitionType::Cube,
        "dissolve" => TransitionType::Dissolve,
        _ => return None,
    };
    let duration = attr(t, "dur").and_then(duration_ms).unwrap_or(300.0).clamp(0.0, 10_000.0);
    Some(SlideTransition { kind, duration: if duration > 0.0 { duration } else { 300.0 }, easing: Easing::Ease })
}

fn navigation(n: Node) -> Option<SlideNavigation> {
    let nav = SlideNavigation {
        show_next: (flag(n, "next") == Some(false)).then_some(false),
        show_prev: (flag(n, "prev") == Some(false)).then_some(false),
        ..SlideNavigation::default()
    };
    (nav != SlideNavigation::default()).then_some(nav)
}

fn base(id: Id, name: String) -> SlideBase {
    SlideBase {
        id,
        name,
        notes: None,
        blocks: Vec::new(),
        background: None,
        background_stack: None,
        transition: None,
        layers: Vec::new(),
        advance_behavior: AdvanceBehavior::User,
        advance_delay_ms: 0,
        revisit_behavior: SlideRevisit::Auto,
        navigation: None,
        audio: None,
        duration: None,
        timeline: None,
        triggers: Vec::new(),
        completion_rule: None,
        a11y: None,
        slide_master_id: None,
        screen_recording: None,
        tts: None,
        freeform_interaction: None,
        overrides: None,
        guides: None,
        show_in_menu: true,
        layout_mode: LayoutMode::Free,
        scroll: None,
        scroll_height: None,
        grid_config: None,
    }
}

/// A "pick one" built from the slide's own objects: which object is each
/// choice and which is right, with the triggers that open Storyline's
/// feedback layers for a right and a wrong answer.
fn pick_one(sc: &Scope, node: Node) -> Option<(FreeformInteraction, Vec<Trigger>)> {
    let choices: Vec<BlockChoice> = children(child(node, "choices")?, "intrFreeChoice")
        .filter_map(|c| {
            let block_id = sc.shapes.get(guid(c, "shpG")?)?.id.clone();
            let correct = child(c, "scoringData").and_then(|s| flag(s, "correct")) == Some(true);
            Some(BlockChoice { block_id, correct })
        })
        .collect();
    if choices.len() < 2 {
        return None;
    }
    let mut feedback = Vec::new();
    if let Some(p) = child(node, "intrProps") {
        for (layer, show, event) in [("corFbG", "showCorFb", TriggerEvent::QuizPass { question_id: None }), ("incFbG", "showIncFb", TriggerEvent::QuizFail { question_id: None })] {
            let Some(layer_id) = guid(p, layer).and_then(|g| sc.layers.get(g)).filter(|_| flag(p, show) != Some(false)) else { continue };
            feedback.push(on(event, TriggerAction::ShowLayer { layer_id: layer_id.clone() }));
        }
    }
    Some((FreeformInteraction::PickOne { choices }, feedback))
}

fn on(event: TriggerEvent, action: TriggerAction) -> Trigger {
    Trigger { id: Id::with_prefix("trigger"), name: None, event, conditions: Vec::new(), state_conditions: Vec::new(), actions: vec![action], once: false, enabled: true }
}

/// Feedback masters are drawn for the stage the theme was made on, not the
/// course's. The button both the screen and its layout place says how one
/// maps onto the other.
fn fit_to_stage(blocks: &mut [scormcraft_core::schema::Block], screen: Node, layout: Node) {
    let button = |n: Node, tag: &str| {
        let l = child(child(child(n, "shapeLst")?, tag)?, "loc")?;
        Some((num(l, "l")?, num(l, "t")?, num(l, "r")?, num(l, "b")?))
    };
    let (Some(to), Some(from)) = (button(screen, "feedBackBtn"), button(layout, "btnPh")) else { return };
    let (sx, sy) = ((to.2 - to.0) / (from.2 - from.0), (to.3 - to.1) / (from.3 - from.1));
    if !(0.25..=4.0).contains(&sx) || !(0.25..=4.0).contains(&sy) {
        return;
    }
    let round = |v: f64| (v * 100.0).round() / 100.0;
    for b in blocks {
        b.base.position.x = round(to.0 + (b.base.position.x - from.0) * sx);
        b.base.position.y = round(to.1 + (b.base.position.y - from.1) * sy);
        b.base.size.width = round(b.base.size.width * sx);
        b.base.size.height = round(b.base.size.height * sy);
    }
}

/// A message longer than its placeholder would run under Continue. Storyline
/// gives it a scrollbar; here the type is made small enough to show it all.
fn keep_off_the_button(blocks: &mut [scormcraft_core::schema::Block]) {
    use scormcraft_core::schema::BlockKind;
    // Continue arrives as a button or as words on a filled box: either way
    // it is the lowest thing with words.
    let Some(button) = blocks.iter().filter(|b| matches!(b.kind, BlockKind::Button { .. } | BlockKind::Text { .. })).map(|b| b.base.position.y).reduce(f64::max) else { return };
    for b in blocks {
        let (top, width) = (b.base.position.y, b.base.size.width);
        let BlockKind::Text { content, style } = &mut b.kind else { continue };
        if top >= button {
            continue;
        }
        let Some(html) = content.get("en-US") else { continue };
        // The words of each paragraph, tags left out.
        let lines: Vec<usize> = html.split("</p>").flat_map(|p| p.split("<br>")).map(letters).filter(|n| *n > 0).collect();
        let sides = style.inset.unwrap_or_default();
        let room = button - top - sides.top - sides.bottom - 4.0;
        let wide = (width - sides.left - sides.right).max(1.0);
        let tall = |size: f64| lines.iter().map(|n| (*n as f64 * size * 0.5 / wide).ceil() * size * style.line_height).sum::<f64>();
        while style.font_size > 11.0 && tall(style.font_size) > room {
            style.font_size -= 0.5;
        }
    }
}

fn letters(html: &str) -> usize {
    let mut inside = false;
    html.chars()
        .filter(|c| {
            let tag = inside || *c == '<';
            inside = tag && *c != '>';
            !tag
        })
        .count()
}

/// The hotspot "click anywhere on the slide" triggers wait for: the size of
/// the stage, under every other object.
fn lay_under(sh: &Shared, blocks: &mut Vec<scormcraft_core::schema::Block>, id: Id) {
    use scormcraft_core::schema::{Block, BlockKind, HotspotShape, Position, Size};
    for b in blocks.iter_mut() {
        b.base.layer_order += 1;
    }
    let (width, height) = sh.stage;
    let kind = BlockKind::Hotspot { shape: HotspotShape::default(), points: None, feedback: None, action: None };
    let mut under = Block::new(Position { x: 0.0, y: 0.0 }, Size { width, height }, kind);
    under.base.id = id;
    under.base.name = Some("Click anywhere".into());
    under.base.layer_order = 0;
    under.base.cursor = Some(scormcraft_core::schema::Cursor::Pointer);
    blocks.insert(0, under);
}

/// A layout's objects parted into those a master can hold and those each
/// slide needs a copy of, with a number saying which were taken. A master is
/// drawn under the slide, so an object also stays if it overlaps one beneath
/// it that stays.
fn split_off_decoration<'d>(objects: &[Node<'d, 'd>], page: &str) -> (Vec<Node<'d, 'd>>, Vec<Node<'d, 'd>>, usize) {
    use std::hash::{Hash, Hasher};
    let bounds = |n: Node| {
        let l = child(n, "loc")?;
        Some((num(l, "l")?, num(l, "t")?, num(l, "r")?, num(l, "b")?))
    };
    let (mut fixed, mut rest) = (Vec::new(), Vec::new());
    let mut staying: Vec<Option<(f64, f64, f64, f64)>> = Vec::new();
    let mut which = std::collections::hash_map::DefaultHasher::new();
    for (i, &n) in objects.iter().enumerate() {
        let at = bounds(n);
        let covers = staying.iter().any(|s| match (s, at) {
            (Some(s), Some(a)) => a.0 < s.2 && s.0 < a.2 && a.1 < s.3 && s.1 < a.3,
            _ => true,
        });
        if !covers && only_drawn(n, page) {
            i.hash(&mut which);
            fixed.push(n);
        } else {
            staying.push(at);
            rest.push(n);
        }
    }
    (fixed, rest, which.finish() as usize)
}

/// Whether a layout object is only ever looked at: nothing on the slide
/// changes it and it does nothing itself, so one copy serves every slide.
fn only_drawn(n: Node, page: &str) -> bool {
    let tag = n.tag_name().name();
    let kind = matches!(tag, "pic" | "svgimage" | "textBox" | "rect" | "roundRect" | "oval" | "ellipse" | "line" | "importedVector" | "triangle" | "rightTriangle") || crate::preset::is_preset(tag);
    kind && n.attribute("g").is_some_and(|g| !g.is_empty() && !page.contains(g))
        && shapes::timing(n).is_none_or(|t| t.start_ms == 0.0 && t.until_end)
        && !n.descendants().any(|d| match d.tag_name().name() {
            "trig" | "state" => true,
            "entr" | "exit" => d.children().any(|c| c.is_element()),
            "hLink" => d.attribute("enabled") == Some("true"),
            "plain" => d.text().is_some_and(|t| t.contains('%')),
            _ => false,
        })
}

/// The master holding `objects`, made the first time a slide asks for it.
fn master_of<'d>(sh: &mut Shared, sc: &mut Scope<'d>, layout: &Layout<'d>, key: (usize, bool, usize), objects: &[Node<'d, 'd>], frame: &Frame) -> Option<Id> {
    if objects.is_empty() {
        return None;
    }
    if let Some((_, made)) = sh.masters.iter().find(|(k, _)| *k == key) {
        return Some(made.id.clone());
    }
    if sh.masters.len() >= MAX_MASTERS {
        return None;
    }
    let mut blocks = shapes::convert_list(sh, sc, objects, frame, &mut Vec::new());
    truncate(sh, &mut blocks, "objects on a slide master");
    let id = Id::with_prefix("master");
    let name = attr(layout.node, "name").filter(|n| !n.trim().is_empty()).map_or_else(|| format!("Layout {}", sh.masters.len() + 1), str::to_owned);
    let name = name.chars().take(scormcraft_core::limits::MAX_NAME).collect();
    let master = scormcraft_core::schema::SlideMaster { id: id.clone(), name, blocks, background: None, a11y: None, placeholders: Vec::new() };
    sh.masters.push((key, master));
    Some(id)
}

/// What the slide itself paints behind its objects: a picture, a colour, or a
/// gradient's first colour. `None` when it leaves that to its layout.
fn own_background(sh: &mut Shared, root: Node) -> Option<Background> {
    let bg = child(root, "bg")?;
    if let Some(picture) = child(bg, "picFill").and_then(|f| guid(f, "assetG")) {
        if let Some((src, _)) = sh.asset(picture) {
            return Some(Background { image: Some(src), ..Background::default() });
        }
    }
    let colour = match child(bg, "solidFill") {
        Some(fill) => child(fill, "clr"),
        None => child(bg, "gradFill").and_then(|g| g.descendants().find(|d| d.tag_name().name() == "clr")),
    };
    let color = colour.and_then(|c| shapes::color_in_with(c, true)).and_then(|c| Color::try_from(c.as_str()).ok())?;
    Some(Background { color: Some(color), ..Background::default() })
}

/// The background colour a layout (or master) paints, if it is a plain fill,
/// under both of the guids slides may name it by. A theme colour stays linked
/// to the course theme where the scheme in force is its.
pub fn layout_background(root: Node) -> Vec<(String, String)> {
    let color = child(root, "bg").and_then(|bg| child(bg, "solidFill")).and_then(|fill| child(fill, "clr")).and_then(|c| shapes::color_in_with(c, true));
    let Some(color) = color else { return Vec::new() };
    ["g", "internalG"].iter().filter_map(|k| guid(root, k)).map(|g| (g.to_owned(), color.clone())).collect()
}
