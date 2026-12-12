//! Storyline objects into SCORMCraft blocks.
//!
//! An object (`textBox`, `pic`, `btn`, `group` ...) has a `loc` rectangle in
//! slide pixels, a timeline context (when it shows), an entrance and exit
//! effect, a list of states (each holding a whole copy of the object as it
//! looks then) and a list of triggers. Text, fill and line come from the
//! object's own elements; anything the importer does not know is left out
//! and counted in the notes.

use std::collections::{HashMap, HashSet};

use scormcraft_core::schema::{
    AnimationType, Block, BlockKind, Border, BorderStyle, ClipPath, Cursor, Easing, Fill, FontStyle, FontWeight, GeneratedVoice, HotspotShape, ImageBlockFit, ImageCrop, MarkerIcon, PopupPosition,
    GradientStop, ObjectState, Position, ShapeKind, Sides, Size, SlideAudio, TextAlign, TextOverflow, TextStyle, TimelineEntry, TimelineMode, VerticalAlign, VideoProvider,
    MAX_AUDIO_MS, MAX_TIMELINE_SEC,
};
use scormcraft_core::schema::{Trigger, TriggerAction, TriggerEvent};
use scormcraft_core::{CaptionSrc, Color, Id, LocaleKey, MediaSrc};
use roxmltree::Node;
use serde_json::{json, Value};

use crate::color::Transform;
use crate::ctx::{Frame, Owner, Pending, Placed, Scope, Shared};
use crate::story::{MediaKind, VarType};
use crate::text::{self, Align, Look, Text};
use crate::vtt;
use crate::xml::{attr, child, children, duration_ms, flag, guid, num};

/// Per-locale text a block may hold, in characters.
const MAX_HTML: usize = scormcraft_core::limits::MAX_BLOCK_CONTENT;
/// Groups nest at most this deep in SCORMCraft.
const MAX_DEPTH: usize = scormcraft_core::limits::MAX_GROUP_DEPTH - 1;
/// Over-deep groups are flattened into their parent, but only this many
/// levels of them; anything deeper is skipped so the walk stays shallow.
const MAX_FLATTEN: usize = 32;
/// Most objects converted from one list of siblings (the schema's list limit),
/// so a crowded slide stops early instead of after building everything.
const MAX_SIBLINGS: usize = 500;
/// A line with no thickness still needs a box to draw in.
const MIN_EXTENT: f64 = 1.0;
/// The height of a line's box: room for the line drawn across its middle.
const LINE_BOX: f64 = 4.0;
/// Stage extents beyond this are certainly mistakes.
const MAX_EXTENT: f64 = 100_000.0;
/// The effect length when an effect names none, in ms.
const DEFAULT_EFFECT_MS: f64 = 500.0;
/// Rounded rectangles round by a sixth of their short side, as in OOXML.
const ROUND_RECT: f64 = 1.0 / 6.0;

type Kids<'d> = HashMap<String, Vec<Node<'d, 'd>>>;

/// Convert a list of sibling objects. Objects that name a `group` as their
/// parent become its children.
pub fn convert_list<'d>(sh: &mut Shared, sc: &mut Scope<'d>, shapes: &[Node<'d, 'd>], frame: &Frame, tl: &mut Vec<TimelineEntry>) -> Vec<Block> {
    let groups: HashSet<&str> = shapes.iter().filter(|n| n.tag_name().name() == "group").filter_map(|n| n.attribute("g")).collect();
    let mut kids: Kids = HashMap::new();
    let mut tops = Vec::new();
    for n in shapes {
        match n.attribute("parentG").filter(|p| groups.contains(p)) {
            Some(p) => kids.entry(p.to_owned()).or_default().push(*n),
            None => tops.push(*n),
        }
    }
    // A group's children are stacked by `zOrder`, which need not be the order
    // they are written in: a picture added to a group can come before the
    // group's background in the file and still be drawn over it.
    for list in kids.values_mut() {
        if list.iter().all(|n| n.attribute("zOrder").and_then(|z| z.parse::<i64>().ok()).is_some()) {
            list.sort_by_key(|n| n.attribute("zOrder").and_then(|z| z.parse::<i64>().ok()));
        }
    }
    convert_nodes(sh, sc, &tops, &kids, frame, tl)
}

fn convert_nodes<'d>(sh: &mut Shared, sc: &mut Scope<'d>, nodes: &[Node<'d, 'd>], kids: &Kids<'d>, frame: &Frame, tl: &mut Vec<TimelineEntry>) -> Vec<Block> {
    if nodes.len() > MAX_SIBLINGS {
        sh.notes.count(format!("only the first {MAX_SIBLINGS} objects of a slide, layer or group were imported"));
    }
    let mut out: Vec<Block> = nodes.iter().take(MAX_SIBLINGS).flat_map(|n| convert_one(sh, sc, *n, kids, frame, tl)).collect();
    for (i, b) in out.iter_mut().enumerate() {
        b.base.layer_order = i.min(scormcraft_core::limits::MAX_ITEMS) as u32;
    }
    out
}

fn convert_one<'d>(sh: &mut Shared, sc: &mut Scope<'d>, node: Node<'d, 'd>, kids: &Kids<'d>, frame: &Frame, tl: &mut Vec<TimelineEntry>) -> Vec<Block> {
    let tag = node.tag_name().name();
    let g = node.attribute("g").unwrap_or_default().to_owned();
    if sc.exclude.contains(&g) || matches!(tag, "radio" | "multiChoiceIntr" | "rsltsIntr" | "freePickOneIntr") {
        return Vec::new();
    }
    if crate::path::is_path(tag) {
        crate::path::found(sc, node);
        return Vec::new();
    }
    let is_sound = child(node, "sndProps").is_some();
    let Some(geo) = geometry(node, frame.origin) else {
        sh.notes.count(format!("{tag} with no position was skipped"));
        return Vec::new();
    };
    let links = LinkMap::of(sh, node);
    let timing = timing(node);

    let made = if is_sound {
        match sound(sh, sc, node, &geo, frame, timing) {
            Some(b) => Some(b),
            None => return Vec::new(),
        }
    } else {
        match tag {
            "line" => text_or_shape(sh, node, &line_geometry(node, &geo), &links, None),
            t if matches!(t, "textBox" | "feedbackTextBox" | "feedBackBtn" | "rect" | "roundRect" | "oval" | "ellipse" | "triangle" | "rightTriangle") || crate::preset::is_preset(t) => {
                let ph = child(node, "ph").and_then(|p| p.attribute("g")).and_then(|g| sc.placeholders.get(g)).copied();
                text_or_shape(sh, node, &geo, &links, ph)
            }
            "btn" => button(sh, node, &geo),
            // A character is a picture of a person in a pose.
            "pic" | "svgimage" | "char" => image(sh, node, &geo),
            t if t.starts_with("clkArea") => Some(hotspot(sh, node, &geo)),
            "slider" => slider(sh, node, &geo),
            "dial" => dial(sh, node, &geo),
            "freeForm" => drawn_line(node, &geo),
            "video" => video(sh, node, &geo),
            "marker" => marker(sh, node, &geo),
            "group" => {
                let inner = group_children(sh, sc, node, &geo, kids, frame, tl);
                match inner {
                    Children::Flat(blocks) => return blocks,
                    Children::Nested(children) if children.is_empty() => None,
                    Children::Nested(children) => Some(new_block(&geo, BlockKind::Group { children })),
                }
            }
            "importedVector" => match freeform(node, &geo) {
                Some(b) => Some(b),
                None => {
                    sh.notes.count("freeform drawings with no path, or too detailed to keep, were skipped");
                    None
                }
            },
            other => {
                sh.notes.count(format!("{other} objects are not supported and were skipped"));
                None
            }
        }
    };
    let Some(mut block) = made else { return Vec::new() };
    decorate(sh, sc, node, &mut block, &g, timing, &links, frame, tag == "group", tl);
    if tag == "textBox" {
        let mut all = vec![block];
        all.extend(companions(sh, sc, node, &geo, &links, &all[0].base.id.clone()));
        return all;
    }
    vec![block]
}

/// What an object's states draw beside it, outside its own box: a checklist
/// line's box, and the tick that appears once it has been visited.
fn companions(sh: &mut Shared, sc: &mut Scope, node: Node, geo: &Geo, links: &LinkMap, owner: &Id) -> Vec<Block> {
    let faces = |state: &str| -> Vec<Node> {
        child(node, "stateLst")
            .into_iter()
            .flat_map(|l| children(l, "state"))
            .filter(|s| attr(*s, "name").is_some_and(|n| n.eq_ignore_ascii_case(state)))
            .filter_map(|s| child(s, "shapeLst"))
            .flat_map(|l| l.children().filter(|c| c.is_element()))
            .collect()
    };
    // Its centre is outside the object's box (whose corner is the origin here).
    let beside = |n: &Node| geometry(*n, (0.0, 0.0)).is_some_and(|g| {
        let (cx, cy) = (g.abs.0 + g.w / 2.0, g.abs.1 + g.h / 2.0);
        cx < 0.0 || cy < 0.0 || cx > geo.w || cy > geo.h
    });
    let placed = |n: &Node| geometry(*n, (0.0, 0.0)).map(|g| Geo { x: round2(geo.x + g.abs.0), y: round2(geo.y + g.abs.1), ..g });
    let normal: Vec<Node> = faces("Normal").into_iter().filter(beside).collect();
    let visited = faces("Visited").into_iter().filter(beside).filter(|v| !normal.iter().any(|n| n.tag_name() == v.tag_name()));
    let mut out = Vec::new();
    for (n, after_visit) in normal.iter().copied().map(|n| (n, false)).chain(visited.map(|n| (n, true))).take(8) {
        let Some(g) = placed(&n) else { continue };
        let made = match n.tag_name().name() {
            "pic" | "svgimage" => image(sh, n, &g),
            "rect" | "roundRect" | "oval" | "ellipse" => text_or_shape(sh, n, &g, links, None),
            _ => None,
        };
        let Some(mut block) = made else { continue };
        block.base.name = attr(n, "name").map(|v| v.chars().take(scormcraft_core::limits::MAX_NAME).collect());
        if after_visit {
            block.base.initial_state = "hidden".into();
            sc.extra.push(Trigger {
                id: Id::with_prefix("trigger"),
                name: None,
                event: TriggerEvent::StateChange { target_id: owner.clone(), state: Some("visited".into()) },
                conditions: Vec::new(),
                state_conditions: Vec::new(),
                actions: vec![TriggerAction::SetState { target_id: block.base.id.clone(), state: "normal".into() }],
                once: false,
                enabled: true,
            });
        }
        out.push(block);
    }
    out
}

// ---------------------------------------------------------------------------
// Geometry and timing
// ---------------------------------------------------------------------------

struct Geo {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// Absolute position, which a group's children are relative to.
    abs: (f64, f64),
    rotation: f64,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `loc` holds the left, top, right and bottom edges. Objects flown in from
/// off the slide can have them reversed, so both orders are read.
fn geometry(n: Node, origin: (f64, f64)) -> Option<Geo> {
    let loc = child(n, "loc")?;
    let (l, t, r, b) = (num(loc, "l")?, num(loc, "t")?, num(loc, "r")?, num(loc, "b")?);
    let (x0, y0) = (l.min(r), t.min(b));
    let clamp = |v: f64| round2(v.clamp(-MAX_EXTENT, MAX_EXTENT));
    // Read as degrees when set; the objects of the one sample file all say -1.
    let rotation = num(n, "rot").filter(|r| *r >= 0.0).map_or(0.0, |r| r.rem_euclid(360.0));
    Some(Geo {
        x: clamp(x0 - origin.0),
        y: clamp(y0 - origin.1),
        w: clamp((r - l).abs()).max(MIN_EXTENT),
        h: clamp((b - t).abs()).max(MIN_EXTENT),
        abs: (x0, y0),
        rotation,
    })
}

/// A Storyline line runs from `loc`'s left-top corner to its right-bottom one,
/// so a vertical line has a box with no width. SCORMCraft draws a line across
/// the middle of its box, so the box becomes the line's length, turned to its
/// angle about the line's midpoint.
fn line_geometry(n: Node, geo: &Geo) -> Geo {
    let Some((dx, dy)) = child(n, "loc").and_then(|loc| Some((num(loc, "r")? - num(loc, "l")?, num(loc, "b")? - num(loc, "t")?))) else {
        return Geo { ..*geo };
    };
    let len = round2(dx.hypot(dy).clamp(MIN_EXTENT, MAX_EXTENT));
    let (cx, cy) = (geo.x + dx.abs() / 2.0, geo.y + dy.abs() / 2.0);
    let angle = dy.atan2(dx).to_degrees();
    Geo {
        x: round2(cx - len / 2.0),
        y: round2(cy - LINE_BOX / 2.0),
        w: len,
        h: LINE_BOX,
        rotation: round2((geo.rotation + angle).rem_euclid(360.0)),
        ..*geo
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub start_ms: f64,
    pub dur_ms: f64,
    pub until_end: bool,
}

/// When the object shows: the first timeline context it has.
pub fn timing(n: Node) -> Option<Timing> {
    let ctx = child(n, "tmCtxLst")?.children().find(|c| {
        let name = c.tag_name().name();
        c.is_element() && name != "paraTmCtx" && name.to_ascii_lowercase().ends_with("tmctx")
    })?;
    Some(Timing {
        start_ms: num(ctx, "start").unwrap_or(0.0).max(0.0),
        dur_ms: num(ctx, "dur").unwrap_or(0.0).max(0.0),
        until_end: flag(ctx, "untilEnd").unwrap_or(false),
    })
}

fn apply_timing(b: &mut Block, t: Timing) {
    let secs = |ms: f64| (ms / 1000.0).clamp(0.0, MAX_TIMELINE_SEC);
    if t.until_end {
        if t.start_ms > 0.0 {
            b.base.timeline_mode = Some(TimelineMode::UntilEnd);
            b.base.start_sec = Some(secs(t.start_ms));
        } else {
            b.base.timeline_mode = Some(TimelineMode::Always);
        }
    } else if t.dur_ms > 0.0 {
        b.base.timeline_mode = Some(TimelineMode::Windowed);
        b.base.start_sec = Some(secs(t.start_ms));
        b.base.duration_sec = Some(secs(t.dur_ms));
    }
}

/// Entrance and exit effects as timeline entries.
fn animations(sh: &mut Shared, n: Node, id: &scormcraft_core::Id, t: Option<Timing>, len_ms: f64, tl: &mut Vec<TimelineEntry>) {
    let Some(effects) = child(n, "animEffect") else { return };
    let t = t.unwrap_or(Timing { start_ms: 0.0, dur_ms: 0.0, until_end: true });
    for phase in effects.children().filter(|c| c.is_element()) {
        let exit = phase.tag_name().name() == "exit";
        for effect in phase.children().filter(|c| c.is_element()) {
            let name = effect.tag_name().name();
            // No wipe out or random effect here: the nearest is a fade.
            let faded = matches!((exit, name), (true, "wipe") | (_, "random"));
            if faded {
                sh.notes.count(format!("{} effect \"{name}\" became a fade", if exit { "exit" } else { "entrance" }));
            }
            let stand_in = faded.then_some(if exit { AnimationType::FadeOut } else { AnimationType::FadeIn });
            let Some(kind) = stand_in.or_else(|| effect_kind(exit, name, effect.attribute("dir").unwrap_or_default())) else {
                sh.notes.count(format!("{} effect \"{name}\" has no match in SCORMCraft and was dropped", if exit { "exit" } else { "entrance" }));
                continue;
            };
            let dur = attr(effect, "dur").and_then(duration_ms).unwrap_or(DEFAULT_EFFECT_MS).clamp(0.0, 60_000.0);
            let start = if exit {
                let end = if t.until_end || t.dur_ms <= 0.0 { len_ms.max(t.start_ms) } else { t.start_ms + t.dur_ms };
                (end - dur).max(t.start_ms)
            } else {
                t.start_ms
            };
            let mut entry = TimelineEntry::new(id.clone(), kind, start, dur);
            entry.easing = if effect.attribute("easingType") == Some("lin") { Easing::Linear } else { Easing::Ease };
            tl.push(entry);
        }
    }
}

/// SCORMCraft's closest effect to one of Storyline's. `dir` is the side a fly
/// effect comes from (entrance) or goes to (exit).
fn effect_kind(exit: bool, name: &str, dir: &str) -> Option<AnimationType> {
    use AnimationType as A;
    Some(match (exit, name) {
        (false, "fade") => A::FadeIn,
        (false, "fly") => match dir {
            "t" | "tl" | "tr" => A::SlideDown,
            "l" | "bl" => A::SlideRight,
            "r" | "br" => A::SlideLeft,
            _ => A::SlideUp,
        },
        (true, "fly") => match dir {
            "t" | "tl" | "tr" => A::SlideOutUp,
            "l" | "bl" => A::SlideOutLeft,
            "r" | "br" => A::SlideOutRight,
            _ => A::SlideOutDown,
        },
        (false, "float") => if dir == "desc" { A::SlideDown } else { A::SlideUp },
        (false, "zoom") => A::ZoomIn,
        // "Shape" reveals the object from its middle outward.
        (false, "shpMask") => A::ZoomIn,
        (true, "shpMask") => A::ZoomOut,
        (false, "grow" | "growShrink") => A::Grow,
        (true, "shrink" | "growShrink") => A::Shrink,
        (false, "wipe") => A::Wipe,
        (false, "bounce") => A::BounceIn,
        (false, "spin" | "spinGrow" | "growTurn") => A::SpinIn,
        (true, "spin" | "spinGrow" | "growTurn") => A::SpinOut,
        // Emphasis effects Storyline lists with the entrance.
        (_, "growEmphasisAnimation") => A::Pulse,
        (_, "shakeEmphasisAnimation") => A::Shake,
        (true, "fade") => A::FadeOut,
        (true, "zoom") => A::ZoomOut,
        (true, "bounce") => A::BounceOut,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Shared block decoration: name, states, timing, triggers
// ---------------------------------------------------------------------------

fn new_block(geo: &Geo, kind: BlockKind) -> Block {
    let mut b = Block::new(Position { x: geo.x, y: geo.y }, Size { width: geo.w, height: geo.h }, kind);
    b.base.rotation = geo.rotation;
    b
}

#[allow(clippy::too_many_arguments)]
fn decorate<'d>(
    sh: &mut Shared,
    sc: &mut Scope<'d>,
    node: Node<'d, 'd>,
    block: &mut Block,
    g: &str,
    timing: Option<Timing>,
    links: &LinkMap,
    frame: &Frame,
    is_group: bool,
    tl: &mut Vec<TimelineEntry>,
) {
    if let Some(name) = attr(node, "name").map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|n| !n.is_empty()) {
        block.base.name = Some(name.chars().take(scormcraft_core::limits::MAX_NAME).collect());
    }
    let (states, initial) = states_of(sh, node, &block.kind);
    if !states.is_empty() {
        sc.states.insert(block.base.id.clone(), states.iter().map(|s| s.name.clone()).collect());
    }
    block.base.initial_state = initial.filter(|i| i == "normal" || states.iter().any(|s| &s.name == i) || is_builtin(i)).unwrap_or_else(|| "normal".into());
    block.base.states = states;
    // An object with states looks like its Normal state; the object around
    // it may still carry the default look it was drawn with (a blue oval
    // whose Normal state is grey). Buttons sort this out for themselves.
    if !matches!(block.kind, BlockKind::Button { .. }) && block.base.fill.is_some() {
        if let Some(face) = normal_face(node) {
            let p = paint(face);
            if let Some(c) = p.fill.as_deref().and_then(color_of) {
                block.base.fill = Some(c);
                block.base.background = p.gradient.clone();
            }
            if let (Some(border), Some(c)) = (block.base.border.as_mut(), p.line.as_ref().and_then(|l| color_of(&l.0))) {
                border.color = c;
            }
        }
    }

    // A group's children carry their own times.
    // A sound waiting to be played stays for as long as the slide does: its
    // time on the timeline is only its own length.
    let waiting = matches!(block.kind, BlockKind::Audio { autoplay: false, .. });
    let times = timing.filter(|_| !is_group && !waiting);
    if let Some(t) = times {
        apply_timing(block, t);
    }
    animations(sh, node, &block.base.id, timing, frame.len_ms, tl);

    let placed = Placed {
        id: block.base.id.clone(),
        start_ms: timing.map_or(0.0, |t| t.start_ms),
        dur_ms: timing.map_or(0.0, |t| t.dur_ms),
        until_end: timing.is_none_or(|t| t.until_end),
        layer: frame.layer.clone(),
        len_ms: frame.len_ms,
        variable: match &block.kind {
            BlockKind::Slider { variable_id, .. } => variable_id.clone(),
            _ => None,
        },
    };
    if let Some(list) = child(node, "trigLst") {
        for trig in children(list, "trig") {
            if trig.attribute("g").is_some_and(|tg| links.consumed.contains(tg)) {
                continue;
            }
            sc.pending.push(Pending { owner: Owner::Object(placed.clone()), trig });
            block.base.cursor = Some(Cursor::Pointer);
        }
    }
    if !g.is_empty() {
        sc.shapes.insert(g.to_owned(), placed);
    }
}

fn is_builtin(name: &str) -> bool {
    scormcraft_core::schema::BUILTIN_STATES.contains(&name)
}

// ---------------------------------------------------------------------------
// Text, shapes and buttons
// ---------------------------------------------------------------------------

/// Text hyperlinks: the URL each link id opens, and the triggers that only
/// exist to make the link (they must not make the whole object clickable).
pub(crate) struct LinkMap {
    urls: HashMap<String, String>,
    consumed: HashSet<String>,
}

impl LinkMap {
    fn of(sh: &mut Shared, node: Node) -> LinkMap {
        let mut map = LinkMap { urls: HashMap::new(), consumed: HashSet::new() };
        let (Some(items), Some(trigs)) = (child(node, "hLinkLst"), child(node, "trigLst")) else { return map };
        for item in children(items, "item") {
            let (Some(id), Some(link)) = (item.attribute("id"), child(item, "txtHlink")) else { continue };
            let Some(tg) = attr(link, "trigG") else { continue };
            map.consumed.insert(tg.to_owned());
            let is_link = |t: &Node| matches!(t.tag_name().name(), "trig" | "hlinkTrig");
            let data = trigs.children().filter(|t| t.is_element() && is_link(t)).find(|t| t.attribute("g") == Some(tg)).and_then(|t| child(t, "data"));
            let url = data.filter(|d| d.attribute("action") == Some("jumpToFileUrl")).and_then(|d| child(d, "other")).and_then(|o| attr(o, "open"));
            match url {
                Some(u) if u.starts_with("https://") && !u.contains(char::is_whitespace) => {
                    map.urls.insert(id.to_owned(), u.to_owned());
                }
                Some(_) => sh.notes.count("text links that are not https:// addresses were left as plain text"),
                None => sh.notes.count("text links that do not open a web address were left as plain text"),
            }
        }
        map
    }
}

fn align_of(n: Node) -> Option<Align> {
    match attr(n, "horzAlign").or_else(|| attr(n, "defHorzAlign"))? {
        "l" => Some(Align::Left),
        "c" => Some(Align::Center),
        "r" => Some(Align::Right),
        // "not" leaves it to the default: a shape centres its words, a text
        // box starts them at the left. Paragraphs that say otherwise keep it.
        "not" if n.tag_name().name() != "textBox" => Some(Align::Center),
        _ => None,
    }
}

/// The text of an object: its authored runs and formatting, else its plain text.
pub(crate) fn text_of(n: Node, links: Option<&LinkMap>) -> Option<Text> {
    let get = |name: &str| child(n, name).and_then(|t| t.text()).unwrap_or_default();
    let (raw, fmt, plain) = (get("text"), get("fmtText"), get("plain").trim());
    // An object with no words can still carry the runs of the one it was
    // copied from; Storyline shows none of them.
    if child(n, "plain").is_some() && plain.is_empty() {
        return None;
    }
    let lookup = |id: &str| links.and_then(|l| l.urls.get(id).cloned());
    if let Some(t) = text::convert(&text::Sources { raw, fmt, plain }, align_of(n), &lookup, MAX_HTML) {
        return Some(t);
    }
    if plain.is_empty() {
        return None;
    }
    let look = Look { align: align_of(n), ..text::base_look(fmt) };
    // Cut the text so that it still fits once escaped and wrapped.
    let whole = text::escape(plain).replace('\n', "<br>");
    if whole.len() + "<p></p>".len() <= MAX_HTML {
        return Some(Text { html: format!("<p>{whole}</p>"), plain: plain.to_owned(), look, cut: false });
    }
    let mut body = String::new();
    for (i, ch) in plain.char_indices() {
        let piece = if ch == '\n' { "<br>".to_owned() } else { text::escape(&ch.to_string()) };
        if body.len() + piece.len() + "<p></p>".len() > MAX_HTML {
            return Some(Text { html: format!("<p>{body}</p>"), plain: plain[..i].to_owned(), look, cut: true });
        }
        body.push_str(&piece);
    }
    Some(Text { html: format!("<p>{body}</p>"), plain: plain.to_owned(), look, cut: false })
}

/// What an object looks like in a state or at rest.
#[derive(Debug, Default, Clone, PartialEq)]
struct Face {
    fill: Option<String>,
    line: Option<String>,
    text_color: Option<String>,
    html: Option<String>,
    plain: Option<String>,
}

impl Face {
    fn of(n: Node) -> Face {
        let t = text_of(n, None);
        let p = paint(n);
        Face {
            fill: p.fill,
            line: p.line.map(|l| l.0),
            text_color: t.as_ref().and_then(|t| t.look.color.clone()),
            html: t.as_ref().map(|t| t.html.clone()),
            plain: t.map(|t| t.plain),
        }
    }
}

#[derive(Debug, Default)]
struct Paint {
    /// A CSS colour, or `transparent` for "no fill"; `None` when the object says nothing.
    fill: Option<String>,
    line: Option<(String, f64)>,
    /// A gradient fill; `fill` then holds its first colour, for where only
    /// one colour fits (a state, a check of what's visible).
    gradient: Option<Fill>,
}

/// Fill and line from an object's `bG`, as theme colours where they are.
fn paint(n: Node) -> Paint {
    paint_with(n, true)
}

/// Fill and line from an object's `bG`; `link` keeps theme colours linked to
/// the course theme, which an SVG's attributes cannot hold.
fn paint_with(n: Node, link: bool) -> Paint {
    let Some(bg) = child(n, "bG") else { return Paint::default() };
    let colour = |f: Node| color_in_with(child(f, "clr")?, link);
    let gradient = child(bg, "gradFill").and_then(gradient_of);
    let fill = match (child(bg, "solidFill"), child(bg, "noFill"), &gradient) {
        (Some(f), _, _) => colour(f),
        (None, Some(_), _) => Some("transparent".to_owned()),
        (None, None, Some(Fill::LinearGradient { stops, .. })) => stops.first().map(|s| s.color.as_str().to_owned()),
        _ => None,
    };
    let line = child(bg, "solidLine").and_then(colour).map(|c| (c, child(bg, "lineStyle").and_then(|l| num(l, "w")).unwrap_or(1.0).clamp(0.0, 100.0)));
    Paint { fill, line, gradient }
}

/// A linear gradient (`gradFill`): its stops (`pos` 0 to 100) in order, at
/// its angle. Storyline's angle is taken as PowerPoint's (0 runs left to
/// right, turning clockwise), which CSS has 90 degrees on.
fn gradient_of(g: Node) -> Option<Fill> {
    let mut stops: Vec<GradientStop> = child(g, "stops")
        .map(|l| {
            children(l, "stop")
                .filter_map(|s| {
                    let offset = (num(s, "pos")? / 100.0).clamp(0.0, 1.0);
                    let color = colour(child(s, "clr")?, false).and_then(|c| color_of(&c))?;
                    Some(GradientStop { color, offset })
                })
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    if stops.len() < 2 {
        return None;
    }
    let angle = num(g, "angle").filter(|a| a.is_finite()).unwrap_or(90.0);
    Some(Fill::LinearGradient { angle: (angle + 90.0).rem_euclid(360.0), stops })
}

/// The colour an element such as `clr` or `foreClr` holds, as a fixed colour.
pub(crate) fn color_in(c: Node) -> Option<String> {
    colour(c, false)
}

/// The colour an element holds; with `link`, a theme colour (`var(--pd-accent1)`)
/// when it is one the course theme has and nothing changes it.
pub(crate) fn color_in_with(c: Node, link: bool) -> Option<String> {
    colour(c, link)
}

/// The colour, with the transforms Storyline writes beside it (`lumMod`,
/// `tint`, `shade`, `satMod` ...) applied, and its transparency.
fn colour(c: Node, link: bool) -> Option<String> {
    let color = c.children().find(|k| k.is_element() && matches!(k.tag_name().name(), "srgbClr" | "schemeClr"))?;
    let val = color.attribute("val")?;
    // Storyline writes these beside the colour or inside it.
    let written = || c.children().chain(color.children()).filter(|k| k.is_element());
    let transforms: Vec<Transform> = written().filter_map(|k| Transform::parse(k.tag_name().name(), k.attribute("val")?.trim().parse().ok()?)).collect();
    let alpha = written().find(|k| k.tag_name().name() == "alpha").and_then(|a| num(a, "val")).map_or(1.0, |a| (a / 100_000.0).clamp(0.0, 1.0));
    let theme = color.tag_name().name() == "schemeClr";
    if link && theme && transforms.is_empty() && alpha >= 0.999 {
        if let Some(v) = text::color_var(val) {
            return Some(v);
        }
    }
    let hex = if theme {
        text::color(val)?
    } else {
        (val.len() == 6 && val.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", val.to_ascii_lowercase()))?
    };
    let rgb = crate::color::parse_hex(&hex)?;
    let rgb = if transforms.is_empty() { rgb } else { crate::color::apply(rgb, &transforms) };
    let hex = if transforms.is_empty() { hex } else { crate::color::to_hex(rgb) };
    if alpha >= 0.999 {
        return Some(hex);
    }
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(format!("rgba({},{},{},{})", channel(rgb.0), channel(rgb.1), channel(rgb.2), round2(alpha)))
}

/// Most points a freeform drawing keeps.
const MAX_PATH_POINTS: usize = 20_000;

/// A freeform drawing (`importedVector`) as an SVG of its path. The path is
/// GDI+'s: a point list in its own coordinates and a type per point (start,
/// line or Bézier control point, with a flag closing the figure), scaled here
/// to the object's box.
fn freeform(node: Node, geo: &Geo) -> Option<Block> {
    use base64::Engine;
    let points: Vec<(f64, f64)> =
        child(node, "points")?.children().filter(|c| c.has_tag_name("point")).filter_map(|p| Some((num(p, "x")?, num(p, "y")?))).take(MAX_PATH_POINTS).collect();
    let types = base64::engine::general_purpose::STANDARD.decode(child(node, "types")?.text()?.trim()).ok()?;
    if points.len() < 2 || types.len() < points.len() {
        return None;
    }
    let (min_x, max_x) = points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
    let (min_y, max_y) = points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
    let (sx, sy) = (geo.w / (max_x - min_x).max(1e-6), geo.h / (max_y - min_y).max(1e-6));
    let at = |i: usize| format!("{:.1} {:.1}", (points[i].0 - min_x) * sx, (points[i].1 - min_y) * sy);
    let mut d = String::new();
    let mut i = 0;
    while i < points.len() {
        match types[i] & 0x07 {
            0 => d.push_str(&format!("M{}", at(i))),
            3 if i + 2 < points.len() => {
                d.push_str(&format!("C{} {} {}", at(i), at(i + 1), at(i + 2)));
                i += 2;
            }
            _ => d.push_str(&format!("L{}", at(i))),
        }
        if types[i] & 0x80 != 0 {
            d.push('Z');
        }
        i += 1;
    }
    let p = paint_with(node, false);
    let fill = p.fill.unwrap_or_else(|| "none".into());
    let fill = if fill == "transparent" { "none".to_owned() } else { fill };
    let stroke = match p.line {
        Some((c, w)) if w > 0.0 => format!(" stroke=\"{c}\" stroke-width=\"{w}\""),
        _ => String::new(),
    };
    let rule = if child(node, "fillMode").and_then(|f| f.text()) == Some("Winding") { "nonzero" } else { "evenodd" };
    let markup = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" overflow=\"visible\"><path d=\"{d}\" fill=\"{fill}\" fill-rule=\"{rule}\"{stroke}/></svg>",
        w = geo.w,
        h = geo.h
    );
    (markup.len() <= scormcraft_core::limits::MAX_BLOCK_BLOB).then(|| new_block(geo, BlockKind::Svg { src: String::new(), markup: Some(markup) }))
}

fn color_of(css: &str) -> Option<Color> {
    Color::try_from(css).ok()
}

pub(crate) fn text_style(look: &Look, node: Node) -> TextStyle {
    let mut s = TextStyle::default();
    // Unformatted text says nothing of its font; the box still records the
    // one it was sized with ("Lato (Body)").
    let recorded = || {
        let resize = child(node, "resize")?;
        text::family(resize.attribute("fontNm")?.split(" (").next()?.trim())
    };
    if let Some(f) = look.family.clone().or_else(recorded).as_ref() {
        s.font_family = f.clone();
    }
    if let Some(px) = look.size_px {
        s.font_size = px;
    }
    // Text that doesn't set its own colour takes the shape's text colour
    // (`bG/foreClr`): white on a dark shape, where the default black would
    // vanish.
    let shape_text = || child(child(node, "bG")?, "foreClr").and_then(|f| color_in_with(f, true));
    if let Some(c) = look.color.clone().or_else(shape_text).as_deref().and_then(color_of) {
        s.color = c;
    }
    if look.bold {
        s.font_weight = FontWeight::W700;
    }
    if look.italic {
        s.font_style = FontStyle::Italic;
    }
    s.text_align = match look.align.unwrap_or(Align::Left) {
        Align::Left => TextAlign::Left,
        Align::Center => TextAlign::Center,
        Align::Right => TextAlign::Right,
        Align::Justify => TextAlign::Justify,
    };
    s.vertical_align = match node.attribute("vertAlign") {
        Some("m") => VerticalAlign::Center,
        Some("b") => VerticalAlign::Bottom,
        // "not" leaves it to the default: a shape centres its words, a
        // text box starts them at the top.
        Some("not") if node.tag_name().name() != "textBox" => VerticalAlign::Center,
        _ => VerticalAlign::Top,
    };
    s.line_height = look.line.unwrap_or(1.2);
    s.inset = inset(node);
    // "Resize shape to fit text": the box grows downward with its words.
    if node.attribute("autoFit") == Some("resize") && node.attribute("wrap") != Some("false") {
        s.overflow = Some(TextOverflow::ExpandY);
    }
    s
}

/// A box only tall enough for one line, holding words that about fill it at
/// most. Storyline showed them on one line; a slightly wider font (or a
/// missing one) must not push the last word out of sight.
fn one_line(plain: &str, style: &TextStyle, geo: &Geo) -> bool {
    let inset = style.inset.unwrap_or_default();
    let line = style.font_size * style.line_height;
    let room = geo.w - inset.left - inset.right;
    !plain.trim().contains('\n') && geo.h - inset.top - inset.bottom < line * 1.8 && (plain.trim().chars().count() as f64) * style.font_size * 0.45 <= room * 1.3
}

/// A text box's margins (`textMargin`); -1 is Storyline's default, about
/// 10 px at the sides and 5 above and below.
fn inset(node: Node) -> Option<Sides> {
    let m = child(node, "textMargin")?;
    let side = |k: &str, default: f64| num(m, k).map(|v| if v < 0.0 { default } else { v.min(500.0) }).unwrap_or(0.0);
    let s = Sides { top: side("t", 5.0), right: side("r", 10.0), bottom: side("b", 5.0), left: side("l", 10.0) };
    (s != Sides::default()).then_some(s)
}

fn border_of(line: &(String, f64), radius: f64) -> Option<Border> {
    Some(Border { width: line.1, color: color_of(&line.0)?, style: BorderStyle::Solid, radius, radii: None })
}

/// A text box, or a shape; a shape with text in it becomes a text block that
/// has the shape's fill and line, as SCORMCraft has no text inside shapes.
fn text_or_shape(sh: &mut Shared, node: Node, geo: &Geo, links: &LinkMap, ph: Option<Node>) -> Option<Block> {
    let tag = node.tag_name().name();
    let mut p = paint(node);
    // What the object leaves unset comes from the placeholder it fills.
    if let Some(ph) = ph {
        let from = paint(ph);
        p.fill = p.fill.or(from.fill);
        p.line = p.line.or(from.line);
    }
    let radius = if tag == "roundRect" { corner_radius(node, geo, ROUND_RECT) } else { 0.0 };
    let has_triggers = child(node, "trigLst").is_some_and(|l| children(l, "trig").next().is_some());
    // Preset shapes (stars, callouts ...) draw as a path; a callout's tail can
    // lie outside the object's rectangle, so its block grows to hold it.
    let outline = crate::preset::outline(node, tag, geo.w, geo.h);
    let flat = outline.is_some().then(|| paint_with(node, false));
    let grown;
    let geo = match &outline {
        Some(o) => {
            grown = Geo { x: round2(geo.x - o.left), y: round2(geo.y - o.top), w: round2(geo.w + o.left + o.right), h: round2(geo.h + o.top + o.bottom), ..*geo };
            &grown
        }
        None => geo,
    };
    // The Normal state is what Storyline draws: an object copied from
    // another can keep the other's words for itself ("Introduction" on the
    // Lesson 1 tile, or on a panel whose Normal state has none) while its
    // Normal state has its own.
    // A state can also draw its words as a text box beside its shape: that is
    // how a Storyline button can carry its label.
    let text = match normal_face(node) {
        Some(f) => text_of(f, Some(links)).or_else(|| f.next_siblings().filter(|n| n.tag_name().name() == "textBox").find_map(|n| text_of(n, Some(links)))),
        None => text_of(node, Some(links)),
    };
    let mut block = match text {
        Some(t) => {
            if t.cut {
                sh.notes.count("text longer than a block holds was cut");
            }
            if mentions_variable(&t.plain) {
                sh.notes.count("text that shows a variable (%Name%) shows its value as the course plays; Storyline's own variables other than the quiz score stay as typed");
            }
            let mut style = text_style(&t.look, node);
            if let Some(o) = outline.as_ref().filter(|o| o.left + o.top + o.right + o.bottom > 0.0) {
                let base = style.inset.unwrap_or_default();
                style.inset = Some(Sides { top: base.top + o.top, right: base.right + o.right, bottom: base.bottom + o.bottom, left: base.left + o.left });
            }
            if ph.is_some() && !matches!(node.attribute("vertAlign"), Some("t" | "m" | "b")) {
                style.vertical_align = text_style(&t.look, ph.unwrap_or(node)).vertical_align;
            }
            // Storyline sizes a "resize to fit" box to its text, so the box
            // says how big the text really is. Text whose formatting came from
            // a stale copy (a box copied from another project keeps that
            // project's 22pt formatting) can be far too big for it: bring it
            // down to the size that fills the box.
            if node.attribute("autoFit") == Some("resize") {
                let inset = style.inset.unwrap_or_default();
                let (w, h) = (geo.w - inset.left - inset.right, geo.h - inset.top - inset.bottom);
                if let Some(size) = fitted_size(&t.plain, style.font_size, style.line_height, w, h) {
                    style.font_size = size;
                }
            }
            if tag == "textBox" && one_line(&t.plain, &style, geo) {
                style.overflow = Some(TextOverflow::Expand);
            }
            // A feedback message is often longer than its placeholder, and
            // Storyline shows all of it, from the top.
            if tag == "feedbackTextBox" {
                style.overflow = Some(TextOverflow::ExpandY);
                style.vertical_align = VerticalAlign::Top;
            }
            // Its button takes the theme's button style, which the file does
            // not spell out: without one the word just floats.
            if tag == "feedBackBtn" {
                style.color = Color::hex("var(--pd-lt1)");
                style.vertical_align = VerticalAlign::Center;
                style.text_align = TextAlign::Center;
                if p.fill.as_deref().is_none_or(|f| f == "transparent") && p.gradient.is_none() {
                    p.fill = Some("var(--pd-accent1)".into());
                }
            }
            let kind = BlockKind::Text { content: sh.localized(t.html.clone()), style };
            new_block(geo, kind)
        }
        None => {
            let visible = p.line.is_some() || p.fill.as_deref().is_some_and(|f| f != "transparent");
            if !visible && !has_triggers {
                return None;
            }
            if let Some(o) = &outline {
                return Some(outlined(geo, o, flat.as_ref().unwrap_or(&p)));
            }
            let shape = match tag {
                "oval" | "ellipse" => ShapeKind::Circle,
                "triangle" => ShapeKind::Triangle,
                "rightTriangle" => ShapeKind::RightTriangle,
                "line" => ShapeKind::Line,
                _ => ShapeKind::Rectangle,
            };
            let color = (shape == ShapeKind::Line).then(|| p.line.as_ref().and_then(|l| color_of(&l.0))).flatten();
            new_block(geo, BlockKind::Shape { shape, icon_id: None, color })
        }
    };
    if let Some(o) = &outline {
        // The outline cuts the text block to shape, which would cut a line
        // round it too. A shape with a line becomes a group: the shape drawn
        // as its outline, with the words over it.
        block.base.clip = Some(ClipPath::Path { d: o.d.clone() });
        if p.line.is_some() {
            let inner = Geo { x: 0.0, y: 0.0, rotation: 0.0, ..*geo };
            let mut shape = outlined(&inner, o, flat.as_ref().unwrap_or(&p));
            shape.base.name = Some("Outline".into());
            block.base.position = Position { x: 0.0, y: 0.0 };
            block.base.rotation = 0.0;
            block.base.fill = Some(Color::hex("transparent"));
            block.base.layer_order = 1;
            return Some(new_block(geo, BlockKind::Group { children: vec![shape, block] }));
        }
        block.base.fill = p.fill.as_deref().and_then(color_of);
        block.base.background = p.gradient.clone();
        return Some(block);
    }
    // Shapes would otherwise paint the default grey.
    block.base.fill = p.fill.as_deref().and_then(color_of).or_else(|| matches!(block.kind, BlockKind::Shape { .. }).then(|| Color::hex("transparent")));
    block.base.background = p.gradient.clone();
    if let Some(line) = &p.line {
        if !matches!(block.kind, BlockKind::Shape { shape: ShapeKind::Line, .. }) {
            block.base.border = border_of(line, radius);
        } else if block.base.fill.as_ref().is_none_or(|f| f.as_str() == "transparent") {
            block.base.fill = color_of(&line.0);
        }
    }
    if block.base.border.is_none() && radius > 0.0 {
        block.base.border = Some(Border { width: 0.0, radius, ..Border::default() });
    }
    Some(block)
}

/// How round an object's corners are: a "pill" button style is round at both
/// ends, and a rounded rectangle says how much of its short side it rounds
/// (Storyline's `radius`, a sixth unless it says otherwise); `otherwise` is
/// the fraction for an object that names no rounded geometry.
fn corner_radius(node: Node, geo: &Geo, otherwise: f64) -> f64 {
    let short = geo.w.min(geo.h);
    if node.attribute("style").is_some_and(|s| s.starts_with("pill")) {
        return round2(short / 2.0);
    }
    let fraction = child(node, "prstGeom").and_then(|g| child(g, "roundRect")).map(|r| num(r, "radius").filter(|v| (0.0..=0.5).contains(v)).unwrap_or(ROUND_RECT));
    round2(short * fraction.unwrap_or(otherwise))
}

/// A shape with no text as an SVG of its outline, filled and lined as the
/// object is.
fn outlined(geo: &Geo, o: &crate::preset::Outline, p: &Paint) -> Block {
    let fill = p.fill.as_deref().filter(|f| *f != "transparent").unwrap_or("none");
    let stroke = match &p.line {
        Some((c, w)) if *w > 0.0 => format!(" stroke=\"{c}\" stroke-width=\"{w}\" stroke-linejoin=\"round\""),
        _ => String::new(),
    };
    let markup = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" overflow=\"visible\"><path d=\"{d}\" fill=\"{fill}\" fill-rule=\"evenodd\"{stroke}/></svg>",
        w = geo.w,
        h = geo.h,
        d = o.d
    );
    new_block(geo, BlockKind::Svg { src: String::new(), markup: Some(markup) })
}

/// Whether text holds a `%Variable%` reference, which Storyline fills in as it plays.
fn mentions_variable(text: &str) -> bool {
    text.split('%').skip(1).step_by(2).zip(text.split('%').skip(2)).any(|(name, _)| {
        !name.is_empty() && name.chars().next().is_some_and(|c| c.is_alphabetic()) && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    })
}

fn button(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    let face = normal_face(node);
    let t = text_of(node, None).or_else(|| face.and_then(|f| text_of(f, None)));
    let (label, look) = match &t {
        // Leading spaces make room for a picture on the button (an icon to
        // the left of the words): kept as no-break spaces, which a browser
        // doesn't fold away.
        Some(t) => {
            let one_line = t.plain.replace('\n', " ");
            let lead = one_line.len() - one_line.trim_start().len();
            let words = one_line.trim();
            let lead = if words.is_empty() { 0 } else { lead.min(20) };
            (format!("{}{words}", "\u{a0}".repeat(lead)), t.look.clone())
        }
        None => (String::new(), Look::default()),
    };
    let mut style = text_style(&Look { align: look.align.or(Some(Align::Center)), ..look }, node);
    // A button copied from another keeps the other's words in its formatted
    // copy, so its label comes from its plain runs, which say only the
    // colour. The copy still has the button style's weight: without it one
    // button of a set came out regular among bold ones.
    if !look.bold {
        let copy = |n: Node| child(n, "fmtText").and_then(|t| t.text()).map(text::base_look);
        if copy(node).or_else(|| face.and_then(copy)).is_some_and(|c| c.bold) {
            style.font_weight = FontWeight::W700;
        }
    }
    // A button's text is centred top to bottom unless it says otherwise
    // (`vertAlign="not"` leaves it to the button style, which centres it).
    if !matches!(node.attribute("vertAlign"), Some("t" | "b")) {
        style.vertical_align = VerticalAlign::Center;
    }
    // A button with only an icon (Storyline's "+" over a picture) shows the
    // icon as its label, in the icon's colour, filling the button.
    let mut label = label;
    if label.is_empty() {
        let pict = face.and_then(|f| child(f, "pict")).or_else(|| child(node, "pict"));
        if let Some(name) = pict.and_then(|p| attr(p, "val")).filter(|v| !v.eq_ignore_ascii_case("default")) {
            match icon_glyph(name) {
                Some(glyph) => {
                    label = glyph.to_owned();
                    style.font_size = ((geo.h.min(geo.w) * 0.6).clamp(8.0, 200.0) * 10.0).round() / 10.0;
                    style.font_weight = FontWeight::W700;
                    style.text_align = TextAlign::Center;
                    style.vertical_align = VerticalAlign::Center;
                    if let Some(c) = pict.and_then(|p| child(p, "clr")).and_then(|c| color_in_with(c, true)).as_deref().and_then(color_of) {
                        style.color = c;
                    }
                }
                None => sh.notes.count(format!("button icon \"{name}\" has no match in SCORMCraft and was left off")),
            }
        }
    }
    let kind = BlockKind::Button { label: sh.localized(label.chars().take(scormcraft_core::limits::MAX_NAME).collect::<String>()), style: Some(style), action: None };
    let mut block = new_block(geo, kind);
    let own = paint(node);
    let from_face = face.map(paint).unwrap_or_default();
    // The Normal state is what the button looks like; the object around it
    // often says "no fill" for itself, which isn't the button's colour.
    let own_says_none = own.fill.as_deref().is_none_or(|f| f == "transparent");
    block.base.background = if own_says_none && from_face.fill.is_some() { from_face.gradient } else { own.gradient };
    let fill = match (own.fill, from_face.fill) {
        (Some(o), Some(f)) if o == "transparent" => Some(f),
        (o, f) => o.or(f),
    };
    let line = own.line.or(from_face.line);
    // Buttons would otherwise paint the default blue.
    block.base.fill = Some(fill.as_deref().and_then(color_of).unwrap_or_else(|| Color::hex("transparent")));
    // The face is what carries the button's style and shape, round or square.
    let radius = corner_radius(face.unwrap_or(node), geo, 0.0);
    block.base.border = line.as_ref().and_then(|l| border_of(l, radius));
    if block.base.border.is_none() && radius > 0.0 {
        block.base.border = Some(Border { width: 0.0, radius, ..Border::default() });
    }
    Some(block)
}

/// The font size at which `text` fills a `w` x `h` box, when at `size` it
/// would need half as much height again as the box has; `None` when it fits
/// near enough. Only ever smaller. Characters are taken as half an em wide.
fn fitted_size(text: &str, size: f64, line_height: f64, w: f64, h: f64) -> Option<f64> {
    if w <= 0.0 || h <= 0.0 || size <= 0.0 {
        return None;
    }
    let height = |s: f64| {
        let per_line = (w / (0.5 * s)).floor().max(1.0);
        let lines: f64 = text.split('\n').map(|p| (p.chars().count() as f64 / per_line).ceil().max(1.0)).sum();
        lines * s * line_height.max(1.0)
    };
    if height(size) <= h * 1.5 {
        return None;
    }
    let mut s = size;
    while s > 8.0 && height(s) > h {
        s -= 0.5;
    }
    Some(s)
}

/// The character that draws a Storyline button icon.
fn icon_glyph(name: &str) -> Option<&'static str> {
    let key: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
    // "ArrowLeft1" is the second drawing of the same arrow.
    let key = key.trim_end_matches(|c: char| c.is_ascii_digit());
    Some(match key {
        "plus" | "add" => "+",
        "minus" | "subtract" => "\u{2212}",
        "check" | "checkmark" | "tick" => "\u{2713}",
        "x" | "close" | "cross" => "\u{2715}",
        "arrowright" | "right" | "next" => "\u{2192}",
        "arrowleft" | "left" | "previous" | "prev" => "\u{2190}",
        "arrowup" | "up" => "\u{2191}",
        "arrowdown" | "down" => "\u{2193}",
        "play" => "\u{25B6}",
        "question" | "questionmark" => "?",
        "info" | "information" => "i",
        "exclamation" | "exclamationmark" => "!",
        _ => return None,
    })
}

/// The shape inside the object's Normal state.
fn normal_face<'d>(node: Node<'d, 'd>) -> Option<Node<'d, 'd>> {
    state_faces(node).into_iter().find(|(name, _)| name.eq_ignore_ascii_case("normal")).map(|(_, face)| face)
}

/// The first solid fill of what a state draws besides the object itself.
fn drawn_fill(face: Node) -> Option<String> {
    face.next_siblings()
        .filter(|n| n.is_element())
        .flat_map(|n| n.descendants().filter(|d| d.is_element() && d.tag_name().name() == "bG"))
        .find_map(|bg| child(bg, "solidFill").and_then(|_| paint(bg.parent()?).fill))
        .filter(|c| c != "transparent")
}

fn state_faces<'d>(node: Node<'d, 'd>) -> Vec<(String, Node<'d, 'd>)> {
    let Some(list) = child(node, "stateLst") else { return Vec::new() };
    children(list, "state")
        .filter_map(|s| {
            let face = child(s, "shapeLst")?.children().find(|c| c.is_element())?;
            Some((attr(s, "name")?.to_owned(), face))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Object states
// ---------------------------------------------------------------------------

/// SCORMCraft's name for a Storyline state.
pub fn state_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    // "down" is not a built-in of the schema, but the player shows it while
    // the pointer is held, under that exact name.
    if is_builtin(&lower) || lower == "down" { lower } else { trimmed.chars().take(scormcraft_core::limits::MAX_NAME).collect() }
}

/// The states other than Normal, with how each differs from Normal, and the
/// state the object starts in.
fn states_of(sh: &mut Shared, node: Node, kind: &BlockKind) -> (Vec<ObjectState>, Option<String>) {
    let faces = state_faces(node);
    let initial = attr(node, "initState").map(state_name);
    if faces.is_empty() {
        return (Vec::new(), initial);
    }
    let base = faces.iter().find(|(n, _)| n.eq_ignore_ascii_case("normal")).map_or_else(|| Face::of(node), |(_, f)| Face::of(*f));
    let mut out: Vec<ObjectState> = Vec::new();
    for (name, face) in &faces {
        let name = state_name(name);
        if name == "normal" || out.iter().any(|s| s.name == name) {
            continue;
        }
        if out.len() >= 49 {
            sh.notes.count("objects with more than 49 states kept only the first 49");
            break;
        }
        let mut f = Face::of(*face);
        let mut o: std::collections::BTreeMap<String, Value> = Default::default();
        // A state drawn as a picture filling the object (a menu tile that
        // shows a photo on hover) shows the picture as the object's background.
        let picture = state_picture(sh, node, *face);
        if let Some(src) = &picture {
            o.insert("background".into(), json!({ "kind": "image", "src": src, "fit": "cover", "position": "center" }));
        } else if f.fill.as_deref() == Some("transparent") {
            // A state that empties the object and draws a picture over it (a
            // hollow dot with a tick or a cross on it) can't bring the picture:
            // the object takes the picture's colour instead of vanishing.
            if let Some(c) = drawn_fill(*face) {
                f.fill = Some(c);
            }
        }
        if picture.is_none() && f.fill != base.fill {
            if let Some(c) = f.fill.as_deref().and_then(color_of) {
                o.insert("fill".into(), json!(c.as_str()));
            }
        }
        if f.line != base.line {
            if let Some(c) = f.line.as_deref().and_then(color_of) {
                o.insert("borderColor".into(), json!(c.as_str()));
            }
        }
        if f.text_color != base.text_color {
            if let Some(c) = f.text_color.as_deref().and_then(color_of) {
                o.insert("textColor".into(), json!(c.as_str()));
            }
        }
        match kind {
            BlockKind::Text { .. } if f.html != base.html => {
                if let Some(h) = &f.html {
                    o.insert("text".into(), json!(h));
                }
            }
            BlockKind::Button { .. } if f.plain != base.plain => {
                if let Some(p) = &f.plain {
                    o.insert("label".into(), json!(p.replace('\n', " ")));
                }
            }
            _ => {}
        }
        out.push(ObjectState { name, overrides: (!o.is_empty()).then_some(o), enter_animation: None, exit_animation: None });
    }
    (out, initial)
}

/// The picture a state is drawn as, when it fills the object: a state face
/// that is a picture covering the whole object (its `loc` counts from the
/// object's corner). A picture that covers only part of the object can't
/// be shown by the state, and is noted.
fn state_picture(sh: &mut Shared, node: Node, face: Node) -> Option<String> {
    if !matches!(face.tag_name().name(), "pic" | "svgimage") {
        return None;
    }
    let size = |n: Node| child(n, "loc").and_then(|l| Some((num(l, "l")?, num(l, "t")?, num(l, "r")?, num(l, "b")?)));
    let ((ol, ot, or, ob), (l, t, r, b)) = (size(node)?, size(face)?);
    let (w, h) = ((or - ol).abs(), (ob - ot).abs());
    // A pixel or two of slack, for pictures drawn to the object's edges.
    let slack = |extent: f64| (extent * 0.02).max(2.0);
    let covers = l.min(r) <= slack(w) && t.min(b) <= slack(h) && l.max(r) >= w - slack(w) && t.max(b) >= h - slack(h);
    if !covers {
        sh.notes.count("pictures a state draws over part of its object were skipped");
        return None;
    }
    let Some((src, _)) = guid(face, "assetG").and_then(|g| sh.asset(g)) else {
        sh.notes.count("pictures whose file is not in the Storyline file were skipped");
        return None;
    };
    Some(src)
}

// ---------------------------------------------------------------------------
// Pictures, video, markers and groups
// ---------------------------------------------------------------------------

fn image(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    // Say what the crop needs before the file is looked for.
    if let (Some(g), Some(rect)) = (guid(node, "assetG"), child(node, "crop").and_then(|c| child(c, "rect"))) {
        if let (Some(r), Some(b)) = (num(rect, "r"), num(rect, "b")) {
            sh.expect_pixels(g, r, b);
        }
    }
    let Some(asset) = guid(node, "assetG").and_then(|g| sh.asset(g)) else {
        sh.notes.count(if node.tag_name().name() == "char" {
            "characters whose picture is not in the Storyline file were skipped"
        } else {
            "pictures whose file is not in the Storyline file were skipped"
        });
        return None;
    };
    let src = MediaSrc::try_from(asset.0).ok()?;
    let alt = child(node, "alt").and_then(|a| a.text()).map(|t| t.trim().chars().take(1000).collect::<String>()).unwrap_or_default();
    let guid = guid(node, "assetG").unwrap_or_default();
    let (mut flip_h, mut flip_v) = (false, false);
    // The crop is a rectangle of the original picture, in its pixels, scaled to
    // the box: a negative scale mirrors the picture.
    let mut crop = None;
    let mut fit = ImageBlockFit::Fill;
    if let Some(c) = child(node, "crop") {
        fit = ImageBlockFit::Cover;
        flip_h = num(c, "scaleX").is_some_and(|s| s < 0.0);
        flip_v = num(c, "scaleY").is_some_and(|s| s < 0.0);
        let rect = child(c, "rect").and_then(|r| Some((num(r, "l")?, num(r, "t")?, num(r, "r")?, num(r, "b")?)));
        // Only against the original: a cropped copy of it is already the part that shows.
        if let (Some((l, t, r, b)), Some((w, h))) = (rect, sh.image_size(guid)) {
            let fits = l >= 0.0 && t >= 0.0 && r > l && b > t && r <= w + 1.5 && b <= h + 1.5;
            if fits && (r - l < w - 1.0 || b - t < h - 1.0) {
                let (x, y) = (l / w, t / h);
                let (cw, ch) = (((r - l) / w).min(1.0 - x), ((b - t) / h).min(1.0 - y));
                // A rectangle that starts at (or just past) the picture's far edge
                // keeps nothing: show the whole picture rather than a crop that is not valid.
                if x < 1.0 && y < 1.0 && cw >= 0.001 && ch >= 0.001 {
                    crop = Some(ImageCrop {
                        x: round4(x),
                        y: round4(y),
                        width: round4(cw),
                        height: round4(ch),
                    });
                }
                fit = ImageBlockFit::Fill;
            } else if fits {
                fit = ImageBlockFit::Fill;
            }
        }
    }
    // A picture that was flipped has its box written from right to left or bottom to top.
    if let Some(loc) = child(node, "loc") {
        flip_h |= matches!((num(loc, "l"), num(loc, "r")), (Some(l), Some(r)) if l > r);
        flip_v |= matches!((num(loc, "t"), num(loc, "b")), (Some(t), Some(b)) if t > b);
    }
    let mut block = new_block(geo, BlockKind::Image { src, alt: sh.localized(alt), fit, filter: None, crop });
    block.base.flip_h = flip_h;
    block.base.flip_v = flip_v;
    Some(block)
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn video(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    if let Some((placeholder, item)) = guid(node, "assetG").and_then(|g| sh.asset(g)) {
        if item.kind == MediaKind::Video {
            let src = MediaSrc::try_from(placeholder).ok()?;
            return Some(new_block(geo, BlockKind::Video { src, provider: VideoProvider::SelfHosted, autoplay: false, captions: None, chapters: Vec::new(), trim_start_ms: None, trim_end_ms: None }));
        }
    }
    let url = ["url", "embed"].into_iter().find_map(|k| child(node, k).and_then(|u| u.text()).and_then(web_address));
    if let Some(url) = url.as_deref() {
        let provider = if url.contains("youtube.com") || url.contains("youtu.be") {
            VideoProvider::Youtube
        } else if url.contains("vimeo.com") {
            VideoProvider::Vimeo
        } else {
            VideoProvider::SelfHosted
        };
        let src = MediaSrc::try_from(url).ok()?;
        // "Play automatically", Storyline's default for a video.
        let autoplay = node.attribute("play") == Some("auto");
        return Some(new_block(geo, BlockKind::Video { src, provider, autoplay, captions: None, chapters: Vec::new(), trim_start_ms: None, trim_end_ms: None }));
    }
    sh.notes.count("videos with no file or web address were skipped");
    None
}

/// The web address a Storyline web video plays: the address itself, or the
/// `src` of the embed code pasted in (`<iframe src="https://www.youtube.com/embed/...">`).
fn web_address(text: &str) -> Option<String> {
    let text = text.trim();
    let url = if text.starts_with("https://") {
        text.to_owned()
    } else {
        let at = text.find("src=")? + 4;
        let rest = &text[at..];
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let inner = &rest[1..];
        inner[..inner.find(quote)?].replace("&amp;", "&")
    };
    (url.starts_with("https://") && !url.contains(char::is_whitespace)).then_some(url)
}

/// A hotspot (`clkAreaRect`, `clkAreaOval` ...): an invisible area that
/// takes clicks and runs the triggers on it.
fn hotspot(sh: &mut Shared, node: Node, geo: &Geo) -> Block {
    let tag = node.tag_name().name();
    let shape = if tag.contains("Oval") || tag.contains("Ellipse") { HotspotShape::Circle } else { HotspotShape::Rectangle };
    if !matches!(tag, "clkAreaRect" | "clkAreaOval" | "clkAreaEllipse") {
        sh.notes.count(format!("{tag} hotspots became rectangular hotspots"));
    }
    new_block(geo, BlockKind::Hotspot { shape, points: None, feedback: None, action: None })
}

/// A slider bound to its variable. The range is the track's start and end
/// and the step the ticks'; the slider looks like SCORMCraft's own.
fn slider(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    let Some((variable, _)) = guid(node, "varG").and_then(|g| sh.vars.get(g)).filter(|(_, kind)| *kind == VarType::Number).cloned() else {
        sh.notes.count("sliders that are not bound to a number variable were skipped");
        return None;
    };
    let track = child(node, "track");
    let min = track.and_then(|t| num(t, "start")).filter(|v| v.is_finite()).unwrap_or(0.0);
    let max = track.and_then(|t| num(t, "end")).filter(|v| v.is_finite() && *v > min).unwrap_or(min + 100.0);
    let step = child(node, "ticks").and_then(|t| num(t, "step")).filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
    let kind = BlockKind::Slider {
        min,
        max,
        step,
        default_value: min,
        variable_id: Some(variable),
        label: None,
        show_value: false,
        track_color: Color::hex("#d1d5db"),
        fill_color: Color::hex("#2563eb"),
    };
    Some(new_block(geo, kind))
}

/// A dial, bound to its number variable when it has one.
fn dial(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    let data = child(node, "dialData")?;
    let variable_id = guid(data, "varG").and_then(|g| sh.vars.get(g)).filter(|(_, kind)| *kind == VarType::Number).map(|(id, _)| id.clone());
    let values = child(data, "values");
    let min = values.and_then(|v| num(v, "start")).filter(|v| v.is_finite()).unwrap_or(0.0);
    let max = values.and_then(|v| num(v, "end")).filter(|v| v.is_finite() && *v > min).unwrap_or(min + 100.0);
    let step = num(data, "increment").filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
    let fill_color = paint(node).fill.as_deref().filter(|f| *f != "transparent").and_then(color_of).unwrap_or_else(|| Color::hex("#2563eb"));
    let kind = BlockKind::Dial { min, max, step, default_value: min, variable_id, label: None, track_color: Color::hex("#d1d5db"), fill_color };
    Some(new_block(geo, kind))
}

/// A line drawn through points given as fractions of the object's box.
fn drawn_line(node: Node, geo: &Geo) -> Option<Block> {
    let points: Vec<String> = child(node, "pts")?
        .children()
        .filter_map(|p| Some((num(p, "x")?, num(p, "y")?)))
        .take(MAX_PATH_POINTS)
        .map(|(x, y)| format!("{:.1},{:.1}", x * geo.w, y * geo.h))
        .collect();
    let (colour, width) = paint_with(node, false).line.filter(|(_, w)| *w > 0.0)?;
    let markup = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" overflow=\"visible\"><polyline points=\"{}\" fill=\"none\" stroke=\"{colour}\" stroke-width=\"{width}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>",
        points.join(" "),
        w = geo.w,
        h = geo.h
    );
    (points.len() > 1).then(|| new_block(geo, BlockKind::Svg { src: String::new(), markup: Some(markup) }))
}

fn marker(sh: &mut Shared, node: Node, geo: &Geo) -> Option<Block> {
    let props = child(node, "markerProps");
    let part = |name: &str| props.and_then(|p| child(p, name)).and_then(|s| text_of(s, None)).map(|t| t.plain).unwrap_or_default();
    let label = part("ttlShp");
    let content = part("descShp");
    let kind = BlockKind::Marker {
        icon: match props.and_then(|p| p.attribute("picto")).unwrap_or_default().to_ascii_lowercase() {
            p if p.contains("info") => MarkerIcon::Info,
            p if p.contains("question") => MarkerIcon::Question,
            p if p.contains("exclam") => MarkerIcon::Exclamation,
            p if p.contains("star") => MarkerIcon::Star,
            _ => MarkerIcon::Pin,
        },
        custom_icon: None,
        label: sh.localized(if label.trim().is_empty() { "Marker".to_owned() } else { label.chars().take(scormcraft_core::limits::MAX_NAME).collect() }),
        content: sh.localized(content.chars().take(MAX_HTML).collect::<String>()),
        popup_position: match props.and_then(|p| p.attribute("pos")).unwrap_or_default() {
            "lc" | "l" => PopupPosition::Left,
            "rc" | "r" => PopupPosition::Right,
            p if p.starts_with('t') => PopupPosition::Top,
            p if p.starts_with('b') => PopupPosition::Bottom,
            _ => PopupPosition::Auto,
        },
        color: paint(node).fill.as_deref().filter(|f| *f != "transparent").and_then(color_of),
    };
    Some(new_block(geo, kind))
}

enum Children {
    /// The group was too deep to keep; its children go in its parent.
    Flat(Vec<Block>),
    Nested(Vec<Block>),
}

fn group_children<'d>(sh: &mut Shared, sc: &mut Scope<'d>, node: Node<'d, 'd>, geo: &Geo, kids: &Kids<'d>, frame: &Frame, tl: &mut Vec<TimelineEntry>) -> Children {
    let g = node.attribute("g").unwrap_or_default();
    let nodes = kids.get(g).cloned().unwrap_or_default();
    if frame.depth >= MAX_DEPTH {
        if frame.flattened >= MAX_FLATTEN {
            sh.notes.count("groups nested far too deeply were skipped");
            return Children::Flat(Vec::new());
        }
        sh.notes.count("groups nested too deeply were flattened");
        let inner = Frame { flattened: frame.flattened + 1, ..frame.clone() };
        return Children::Flat(convert_nodes(sh, sc, &nodes, kids, &inner, tl));
    }
    let inner = Frame { origin: geo.abs, depth: frame.depth + 1, ..frame.clone() };
    Children::Nested(convert_nodes(sh, sc, &nodes, kids, &inner, tl))
}

// ---------------------------------------------------------------------------
// Narration and sound
// ---------------------------------------------------------------------------

/// A sound object. The first one on the slide itself is the slide's
/// narration; any other becomes a hidden audio block on the timeline.
fn sound<'d>(sh: &mut Shared, sc: &mut Scope<'d>, node: Node<'d, 'd>, geo: &Geo, frame: &Frame, timing: Option<Timing>) -> Option<Block> {
    let Some((placeholder, item)) = guid(node, "assetG").and_then(|g| sh.asset(g)) else {
        sh.notes.count("sounds whose file is not in the Storyline file were skipped");
        return None;
    };
    let props = child(node, "sndProps");
    let captions_guid = props.and_then(|p| guid(p, "ccG")).map(str::to_owned);
    let dur = timing.map_or(0.0, |t| t.dur_ms);
    let limit = if dur > 0.0 { dur } else { MAX_AUDIO_MS };
    // A sound that waits to be played, or that triggers hang on, has to be
    // an object; narration starts by itself.
    let waits = props.and_then(|p| p.attribute("advMode")) == Some("user");
    let triggered = child(node, "trigLst").is_some_and(|l| children(l, "trig").next().is_some());
    let on_slide = frame.layer.is_none() && frame.depth == 0 && sc.audio.is_none() && !waits && !triggered;
    let src = MediaSrc::try_from(placeholder).ok()?;

    if on_slide {
        let mut audio = SlideAudio::new([(sh.locale.clone(), src)].into());
        audio.duration_ms = (dur > 0.0).then_some(dur.min(MAX_AUDIO_MS));
        if let Some(text) = captions_guid.as_deref().and_then(|g| sh.file_text(g)) {
            let cues = vtt::parse(&text, limit);
            if !cues.is_empty() {
                audio.captions.insert(sh.locale.clone(), cues);
            }
        }
        if let Some(tts) = &item.tts {
            let voice = tts.voice_id.clone().filter(|v| !v.is_empty() && v.bytes().all(|b| (0x20..=0x7e).contains(&b)) && v.len() <= 255);
            if let Some(voice) = voice {
                audio.generated.insert(sh.locale.clone(), GeneratedVoice { engine: "elevenlabs".into(), voice, speed: 1.0, text: tts.text.clone() });
            }
        }
        sc.audio_start_ms = timing.map_or(0.0, |t| t.start_ms);
        sc.audio = Some(audio);
        return None;
    }

    let captions = captions_guid.as_deref().and_then(|g| {
        let (p, _) = sh.asset(g)?;
        let src = CaptionSrc::try_from(p).ok()?;
        Some(std::collections::BTreeMap::<LocaleKey, CaptionSrc>::from([(sh.locale.clone(), src)]))
    });
    if frame.layer.is_none() {
        sh.notes.count("extra sounds on a slide became hidden audio blocks");
    }
    Some(new_block(geo, BlockKind::Audio { src, autoplay: !waits, voiceover: None, captions, show_on_canvas: Some(false) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_margins_become_an_inset_with_storylines_defaults() {
        let of = |m: &str| {
            let xml = format!("<textBox>{m}</textBox>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            inset(doc.root_element())
        };
        assert_eq!(of(r#"<textMargin l="30" t="20" r="20" b="20"/>"#), Some(Sides { top: 20.0, right: 20.0, bottom: 20.0, left: 30.0 }));
        assert_eq!(of(r#"<textMargin l="-1" t="-1" r="7" b="-1"/>"#), Some(Sides { top: 5.0, right: 7.0, bottom: 5.0, left: 10.0 }));
        assert_eq!(of(r#"<textMargin l="0" t="0" r="0" b="0"/>"#), None);
        assert_eq!(of(""), None);
    }

    #[test]
    fn a_gradient_fill_comes_across_with_its_first_colour_as_the_fill() {
        let xml = r#"<btn><bG><gradFill type="lin" angle="270"><stops><stop pos="100"><clr><srgbClr val="5E5A8C"/></clr></stop><stop pos="30"><clr><srgbClr val="827DAE"/></clr></stop></stops></gradFill></bG></btn>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let p = paint(doc.root_element());
        assert_eq!(p.fill.as_deref(), Some("#827dae"), "the first stop stands in where one colour fits");
        let Some(Fill::LinearGradient { angle, stops }) = p.gradient else { panic!("{:?}", p.gradient) };
        assert_eq!(angle, 0.0);
        assert_eq!(stops.iter().map(|s| (s.color.as_str().to_owned(), s.offset)).collect::<Vec<_>>(), vec![("#827dae".to_owned(), 0.3), ("#5e5a8c".to_owned(), 1.0)]);
        let one = roxmltree::Document::parse(r#"<btn><bG><gradFill><stops><stop pos="0"><clr><srgbClr val="000000"/></clr></stop></stops></gradFill></bG></btn>"#).unwrap();
        assert!(paint(one.root_element()).gradient.is_none(), "one stop is no gradient");
    }

    #[test]
    fn unset_alignment_centres_a_shapes_words_not_a_text_boxs() {
        let of = |xml: &str| align_of(roxmltree::Document::parse(xml).unwrap().root_element());
        assert_eq!(of(r#"<roundRectCallout horzAlign="not" defHorzAlign="l"/>"#), Some(Align::Center));
        assert_eq!(of(r#"<textBox horzAlign="not" defHorzAlign="l"/>"#), None);
        assert_eq!(of(r#"<rect horzAlign="r"/>"#), Some(Align::Right));
        assert_eq!(of(r#"<rect defHorzAlign="l"/>"#), Some(Align::Left));
    }

    #[test]
    fn text_too_big_for_its_resize_to_fit_box_is_brought_down() {
        let words = "The quick brown fox jumps over the lazy dog. ".repeat(8);
        // 360 characters at 29px in a 280 x 252 box: about 650px high.
        let s = fitted_size(words.trim(), 29.0, 1.2, 280.0, 252.0).unwrap();
        assert!((14.0..=18.0).contains(&s), "{s}");
        assert_eq!(fitted_size(words.trim(), 16.0, 1.2, 280.0, 252.0), None, "fits already");
        assert_eq!(fitted_size("Hi", 29.0, 1.2, 280.0, 36.0), None);
    }

    #[test]
    fn a_web_video_plays_the_address_in_its_embed_code() {
        let code = r#"<iframe width="560" height="315" src="https://www.youtube.com/embed/abc123?si=x&amp;y=1" title="YouTube video player"></iframe>"#;
        assert_eq!(web_address(code).as_deref(), Some("https://www.youtube.com/embed/abc123?si=x&y=1"));
        assert_eq!(web_address(" https://vimeo.com/1 ").as_deref(), Some("https://vimeo.com/1"));
        assert_eq!(web_address(r#"<iframe src="http://example.com/v"></iframe>"#), None, "https only");
        assert_eq!(web_address("<iframe></iframe>"), None);
    }

    #[test]
    fn text_without_a_colour_takes_the_shapes_text_colour() {
        let style = |text_color: Option<&str>| {
            let xml = r#"<rect><bG><solidFill><clr><srgbClr val="000000"/></clr></solidFill><foreClr><srgbClr val="FFFFFF"/></foreClr></bG></rect>"#;
            let doc = roxmltree::Document::parse(xml).unwrap();
            text_style(&Look { color: text_color.map(str::to_owned), ..Look::default() }, doc.root_element())
        };
        assert_eq!(style(None).color.to_string(), "#ffffff", "white on the black panel, not the default black");
        assert_eq!(style(Some("#ff0000")).color.to_string(), "#ff0000", "the text's own colour wins");
    }

    #[test]
    fn a_freeform_is_its_path_scaled_to_its_box() {
        // A triangle (start, line, line + close) and a curve (start, Bézier x3).
        let types = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode([0u8, 1, 0x81, 0, 3, 3, 3])
        };
        let xml = format!(
            r#"<importedVector g="v"><bG><solidFill><clr><srgbClr val="FF0066"/></clr></solidFill></bG><loc l="10" t="20" r="30" b="40"/>
            <points><point x="100" y="100"/><point x="200" y="100"/><point x="100" y="200"/><point x="100" y="150"/><point x="120" y="150"/><point x="140" y="150"/><point x="200" y="200"/></points>
            <types>{types}</types><fillMode>Alternate</fillMode></importedVector>"#
        );
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let node = doc.root_element();
        let b = freeform(node, &geometry(node, (0.0, 0.0)).unwrap()).unwrap();
        let BlockKind::Svg { markup: Some(m), .. } = &b.kind else { panic!("not svg") };
        assert!(m.contains(r#"d="M0.0 0.0L20.0 0.0L0.0 20.0ZM0.0 10.0C4.0 10.0 8.0 10.0 20.0 20.0""#), "{m}");
        assert!(m.contains(r##"fill="#ff0066" fill-rule="evenodd""##), "{m}");
        assert_eq!((b.base.position.x, b.base.size.width), (10.0, 20.0));
    }

    #[test]
    fn effects_map_to_the_closest_scormcraft_animation() {
        use AnimationType as A;
        assert_eq!(effect_kind(false, "fade", "none"), Some(A::FadeIn));
        assert_eq!(effect_kind(false, "fly", "b"), Some(A::SlideUp));
        assert_eq!(effect_kind(false, "fly", "r"), Some(A::SlideLeft));
        assert_eq!(effect_kind(false, "fly", "l"), Some(A::SlideRight));
        assert_eq!(effect_kind(false, "fly", "t"), Some(A::SlideDown));
        assert_eq!(effect_kind(false, "float", "asc"), Some(A::SlideUp));
        assert_eq!(effect_kind(true, "fade", "none"), Some(A::FadeOut));
        assert_eq!(effect_kind(true, "fly", "b"), Some(A::SlideOutDown));
        assert_eq!(effect_kind(true, "fly", "l"), Some(A::SlideOutLeft));
        assert_eq!(effect_kind(true, "mystery", ""), None);
        assert_eq!(effect_kind(false, "swivel", ""), None);
    }

    #[test]
    fn variable_references_are_spotted() {
        assert!(mentions_variable("%Quiz1.ScorePoints% / 30 points"));
        assert!(mentions_variable("Hi %Learner%!"));
        assert!(!mentions_variable("100% sure"));
        assert!(!mentions_variable("50% and 60% of it"));
        assert!(!mentions_variable("no percent signs"));
    }

    #[test]
    fn state_names() {
        assert_eq!(state_name("Normal"), "normal");
        assert_eq!(state_name(" Hover "), "hover");
        assert_eq!(state_name("Drop Correct"), "Drop Correct");
        assert_eq!(state_name("Down"), "down");
    }

    #[test]
    fn transparency_written_inside_the_colour_is_kept() {
        let see_through = |alpha: u32| {
            let xml = format!(r#"<o><bG><solidFill><clr><srgbClr val="FBFBFB"><alpha val="{alpha}"/></srgbClr></clr></solidFill></bG></o>"#);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            paint(doc.root_element()).fill
        };
        assert_eq!(see_through(80_000).as_deref(), Some("rgba(251,251,251,0.8)"));
        assert_eq!(see_through(0).as_deref(), Some("rgba(251,251,251,0)"));
    }

    #[test]
    fn colours_come_from_the_fill_and_keep_transparency() {
        let doc = roxmltree::Document::parse(
            r#"<o><bG><solidFill><clr><srgbClr val="29B494"/><alpha val="50000"/></clr></solidFill>
               <solidLine><clr><schemeClr val="accent3"/></clr></solidLine><lineStyle w="3"/></bG></o>"#,
        )
        .unwrap();
        let p = paint(doc.root_element());
        assert_eq!(p.fill.as_deref(), Some("rgba(41,180,148,0.5)"));
        assert_eq!(p.line, Some(("#a5a5a5".to_owned(), 3.0)));
        let none = roxmltree::Document::parse("<o><bG><noFill/><noLine/></bG></o>").unwrap();
        assert_eq!(paint(none.root_element()).fill.as_deref(), Some("transparent"));
        let nothing = roxmltree::Document::parse("<o/>").unwrap();
        assert!(paint(nothing.root_element()).fill.is_none());
    }

    #[test]
    fn geometry_reads_either_corner_order_and_makes_children_relative() {
        let doc = roxmltree::Document::parse(r#"<o rot="30"><loc l="960" t="4" r="320" b="545"/></o>"#).unwrap();
        let g = geometry(doc.root_element(), (300.0, 0.0)).unwrap();
        assert_eq!((g.x, g.y, g.w, g.h, g.rotation), (20.0, 4.0, 640.0, 541.0, 30.0));
        let unset = roxmltree::Document::parse(r#"<o rot="-1"><loc l="0" t="0" r="10" b="0"/></o>"#).unwrap();
        let g = geometry(unset.root_element(), (0.0, 0.0)).unwrap();
        assert_eq!((g.h, g.rotation), (MIN_EXTENT, 0.0));
        assert!(geometry(roxmltree::Document::parse("<o/>").unwrap().root_element(), (0.0, 0.0)).is_none());
    }

    #[test]
    fn timing_reads_the_first_context() {
        let doc = roxmltree::Document::parse(r#"<o><tmCtxLst><paraTmCtx start="9"/><txtTmCtx start="3500" dur="8438" untilEnd="true"/></tmCtxLst></o>"#).unwrap();
        let t = timing(doc.root_element()).unwrap();
        assert_eq!((t.start_ms, t.dur_ms, t.until_end), (3500.0, 8438.0, true));
    }
}
