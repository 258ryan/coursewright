//! Animation effects on the current slide (or on the layer being edited): the catalogue the Animation pane
//! offers, and the edits it and the timeline make.
//!
//! A block has at most one entrance and one exit, any number of emphasis
//! effects, and any number of motion paths. Effects are timeline entries,
//! addressed by their index in the timeline being edited (the slide's, or the
//! active layer's: see [`layers::scope_mut`]); motion paths live on
//! the block and are addressed by id.

use scormcraft_core::schema::{AnimationType, Block, Easing, MotionPath, MotionPathType, Position, Slide, Timeline, TimelineEntry};
use scormcraft_core::Id;

use super::actions::{selected_blocks, ANIMATION_MS};
use super::inspector::type_label;
use super::layers::{self, edit_blocks, patch_scope};
use scormcraft_edit::ops::{find_in, find_in_mut};
use super::Doc;
use crate::i18n::{mark, tr};

/// What an effect does to its block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// Brings the block in; it is hidden until the effect starts.
    Entrance,
    /// Draws attention while the block is on screen.
    Emphasis,
    /// Takes the block away; it stays gone afterwards.
    Exit,
}

impl Category {
    pub const ALL: [Category; 3] = [Category::Entrance, Category::Emphasis, Category::Exit];

    pub fn label(self) -> &'static str {
        match self {
            Category::Entrance => mark("Entrance"),
            Category::Emphasis => mark("Emphasis"),
            Category::Exit => mark("Exit"),
        }
    }

    /// CSS class for the category's colour.
    pub fn class(self) -> &'static str {
        match self {
            Category::Entrance => "entrance",
            Category::Emphasis => "emphasis",
            Category::Exit => "exit",
        }
    }
}

/// Every effect the player can play, by category, with its name.
pub const EFFECTS: [(AnimationType, Category, &str); 29] = [
    (AnimationType::FadeIn, Category::Entrance, mark("Fade")),
    (AnimationType::SlideUp, Category::Entrance, mark("Fly in from below")),
    (AnimationType::SlideDown, Category::Entrance, mark("Fly in from above")),
    (AnimationType::SlideLeft, Category::Entrance, mark("Fly in from right")),
    (AnimationType::SlideRight, Category::Entrance, mark("Fly in from left")),
    (AnimationType::ZoomIn, Category::Entrance, mark("Zoom")),
    (AnimationType::Grow, Category::Entrance, mark("Grow")),
    (AnimationType::BounceIn, Category::Entrance, mark("Bounce")),
    (AnimationType::SpinIn, Category::Entrance, mark("Spin in")),
    (AnimationType::Flip, Category::Entrance, mark("Flip")),
    (AnimationType::Wipe, Category::Entrance, mark("Wipe")),
    (AnimationType::RandomBarsIn, Category::Entrance, mark("Random bars")),
    (AnimationType::Typewriter, Category::Entrance, mark("Typewriter")),
    (AnimationType::Blur, Category::Entrance, mark("Blur in")),
    (AnimationType::Pulse, Category::Emphasis, mark("Pulse")),
    (AnimationType::Shake, Category::Emphasis, mark("Shake")),
    (AnimationType::Spin, Category::Emphasis, mark("Spin")),
    (AnimationType::Float, Category::Emphasis, mark("Float")),
    (AnimationType::FadeOut, Category::Exit, mark("Fade out")),
    (AnimationType::ZoomOut, Category::Exit, mark("Zoom out")),
    (AnimationType::Shrink, Category::Exit, mark("Shrink")),
    (AnimationType::BounceOut, Category::Exit, mark("Bounce out")),
    (AnimationType::SlideOutLeft, Category::Exit, mark("Fly out to left")),
    (AnimationType::SlideOutRight, Category::Exit, mark("Fly out to right")),
    (AnimationType::SlideOutUp, Category::Exit, mark("Fly out to top")),
    (AnimationType::SlideOutDown, Category::Exit, mark("Fly out to bottom")),
    (AnimationType::SpinOut, Category::Exit, mark("Spin out")),
    (AnimationType::WipeOut, Category::Exit, mark("Wipe out")),
    (AnimationType::RandomBarsOut, Category::Exit, mark("Random bars out")),
];

/// The easing curves, with their names.
pub const EASINGS: [(Easing, &str); 6] = [
    (Easing::Ease, mark("Smooth")),
    (Easing::Linear, mark("Linear")),
    (Easing::EaseIn, mark("Ease in")),
    (Easing::EaseOut, mark("Ease out")),
    (Easing::EaseInOut, mark("Ease in and out")),
    (Easing::Bounce, mark("Bounce")),
];

/// Motion path shapes, with their names and icons.
pub const PATHS: [(MotionPathType, &str, &str); 5] = [
    (MotionPathType::Line, mark("Line"), "line"),
    (MotionPathType::Arc, mark("Arc"), "path-arc"),
    (MotionPathType::Circle, mark("Circle"), "circle"),
    (MotionPathType::Loop, mark("Loop"), "path-loop"),
    (MotionPathType::Custom, mark("Custom"), "path-custom"),
];

/// Effects that scale or turn, for which the origin matters.
pub fn uses_origin(a: AnimationType) -> bool {
    use AnimationType::*;
    matches!(a, ZoomIn | ZoomOut | Grow | Shrink | BounceIn | BounceOut | Pulse | Spin | SpinIn | SpinOut | Flip)
}

pub fn category_of(a: AnimationType) -> Category {
    EFFECTS.iter().find(|e| e.0 == a).map_or(Category::Entrance, |e| e.1)
}

pub fn effect_name(a: AnimationType) -> &'static str {
    EFFECTS.iter().find(|e| e.0 == a).map_or(tr("None"), |e| tr(e.2))
}

pub fn path_name(k: MotionPathType) -> &'static str {
    PATHS.iter().find(|p| p.0 == k).map_or(tr("Path"), |p| tr(p.1))
}

/// Longest label a list shows before cutting it with an ellipsis.
const LABEL_CHARS: usize = 32;

/// A block's name for lists: its own name, else what it says (a text's
/// first words, a button's label, a picture's alt text), else its kind.
pub fn block_label(b: &Block) -> String {
    use scormcraft_core::schema::BlockKind;
    if let Some(n) = b.base.name.clone().filter(|n| !n.trim().is_empty()) {
        return n;
    }
    let first = |m: &scormcraft_core::schema::BlockLocalizedString| m.0.values().next().map(|s| plain_text(s));
    let said = match &b.kind {
        BlockKind::Text { content, .. } => first(content),
        BlockKind::Button { label, .. } => first(label),
        BlockKind::Image { alt, .. } => first(alt),
        BlockKind::Marker { label, .. } => first(label),
        _ => None,
    }
    .filter(|s| !s.is_empty());
    match said {
        Some(s) if s.chars().count() > LABEL_CHARS => format!("{}…", s.chars().take(LABEL_CHARS - 1).collect::<String>().trim_end()),
        Some(s) => s,
        None => {
            let kind = type_label(b.kind.type_name());
            let mut c = kind.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or(kind)
        }
    }
}

/// What the Animations pane calls `object`: its label, found anywhere in
/// `blocks` (rows, columns, grids and groups hold the animated blocks of a
/// flow layout), or "Missing object" when nothing has that id.
pub fn object_name(blocks: &[Block], object: &Id) -> String {
    find_in(blocks, object).map(block_label).unwrap_or_else(|| tr("Missing object").into())
}

/// The icon lists show for a block's kind.
pub fn block_icon(b: &Block) -> &'static str {
    match b.kind.type_name() {
        "text" => "text",
        "image" => "picture",
        "video" => "video",
        "audio" => "audio",
        "button" => "button",
        "hotspot" => "hotspot",
        _ => "shape",
    }
}

/// Rich text as one line of plain words.
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                tag = true;
                out.push(' ');
            }
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&nbsp;", " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One row of the Animation pane: an effect or a motion path.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Effect { index: usize, entry: TimelineEntry },
    Path { block: Id, path: MotionPath },
}

impl Item {
    pub fn object(&self) -> &Id {
        match self {
            Item::Effect { entry, .. } => &entry.object_id,
            Item::Path { block, .. } => block,
        }
    }

    /// When it starts, in ms from slide (or layer) start. `blocks` are the
    /// ones being edited.
    pub fn start(&self, blocks: &[Block]) -> f64 {
        match self {
            Item::Effect { entry, .. } => entry.start_time,
            Item::Path { block, path } => path.start_time.unwrap_or_else(|| appears(blocks, block)),
        }
    }

    /// How long it plays, every repeat included, in ms.
    pub fn length(&self) -> f64 {
        match self {
            Item::Effect { entry, .. } => entry.total_duration(),
            Item::Path { path, .. } => path.duration,
        }
    }

    /// A key that stays the same while the item is edited.
    pub fn key(&self) -> String {
        match self {
            Item::Effect { index, .. } => format!("e{index}"),
            Item::Path { path, .. } => format!("p{}", path.id),
        }
    }
}

/// When `block` appears among `blocks`, in ms.
pub fn appears(blocks: &[Block], block: &Id) -> f64 {
    find_in(blocks, block).and_then(|b| b.base.start_sec).unwrap_or(0.0) * 1000.0
}

/// Every effect and motion path in the timeline being edited (`slide`'s, or
/// its layer's when `layer` is one of its layers), in the order they start.
pub fn items(slide: &Slide, layer: Option<&Id>) -> Vec<Item> {
    let blocks = edit_blocks(slide, layer);
    let mut out: Vec<Item> = layers::edit_timeline(slide, layer)
        .into_iter()
        .flat_map(|t| t.entries.iter().enumerate())
        .map(|(index, entry)| Item::Effect { index, entry: entry.clone() })
        .collect();
    // Blocks inside rows, columns, grids and groups animate like any other.
    for top in blocks {
        top.walk(&mut |b| out.extend(b.base.motion_paths.iter().map(|p| Item::Path { block: b.id().clone(), path: p.clone() })));
    }
    out.sort_by(|a, b| a.start(blocks).total_cmp(&b.start(blocks)));
    out
}

/// Add `animation` to each selected block. A block's entrance or exit is
/// replaced, keeping its timing; emphasis effects are added after the
/// block's last effect. Entrances start when the block appears; exits end
/// when it leaves (or 2 s after it appears, if it stays).
pub fn add_effect(doc: Doc, animation: AnimationType) {
    let blocks = selected_blocks(doc);
    if blocks.is_empty() {
        return;
    }
    let category = category_of(animation);
    patch_scope(doc, "timeline.add", |scope| {
        let timeline = scope.timeline.get_or_insert_with(Timeline::default);
        for b in &blocks {
            let appear = b.base.start_sec.unwrap_or(0.0) * 1000.0;
            let mine = |e: &TimelineEntry| &e.object_id == b.id();
            let replaced = (category != Category::Emphasis)
                .then(|| timeline.entries.iter().position(|e| mine(e) && category_of(e.animation) == category))
                .flatten()
                .map(|i| timeline.entries.remove(i));
            let entry = match (replaced, category) {
                (Some(old), _) => TimelineEntry { animation, ..old },
                (None, Category::Entrance) => TimelineEntry::new(b.id().clone(), animation, appear, ANIMATION_MS),
                (None, Category::Exit) => {
                    let start = match b.base.duration_sec {
                        Some(d) => (appear + d * 1000.0 - ANIMATION_MS).max(appear),
                        None => appear + 2000.0,
                    };
                    TimelineEntry::new(b.id().clone(), animation, start, ANIMATION_MS)
                }
                (None, Category::Emphasis) => {
                    let after = timeline.entries.iter().filter(|e| mine(e)).map(|e| e.start_time + e.total_duration()).fold(appear, f64::max);
                    TimelineEntry::new(b.id().clone(), animation, after, ANIMATION_MS * 2.0)
                }
            };
            timeline.entries.push(entry);
        }
    });
    doc.seal();
}

/// Change the effect at `index`. Typing in a field merges into one undo
/// step per field; `field` names it.
pub fn update_effect(doc: Doc, index: usize, field: &str, f: impl FnOnce(&mut TimelineEntry)) {
    patch_scope(doc, &format!("effect{index}.{field}"), |scope| {
        if let Some(e) = scope.timeline.as_mut().and_then(|t| t.entries.get_mut(index)) {
            f(e);
        }
    });
}

pub fn remove_effect(doc: Doc, index: usize) {
    patch_scope(doc, "timeline.remove", |scope| {
        if let Some(t) = scope.timeline.as_mut() {
            if index < t.entries.len() {
                t.entries.remove(index);
            }
        }
    });
    doc.seal();
}

/// Give each selected block a motion path of `kind`, 200px to the right
/// (a custom path bends through a point above halfway).
pub fn add_path(doc: Doc, kind: MotionPathType) {
    let ids: Vec<Id> = selected_blocks(doc).iter().map(|b| b.id().clone()).collect();
    patch_scope(doc, "motion.add", |scope| {
        for id in &ids {
            let Some(b) = find_in_mut(scope.blocks, id) else { continue };
            let points = (kind == MotionPathType::Custom).then(|| vec![Position { x: 100.0, y: -80.0 }]);
            b.base.motion_paths.push(MotionPath {
                id: Id::new(),
                object_id: b.id().clone(),
                kind,
                points,
                start_position: None,
                end_position: Some(Position { x: 200.0, y: 0.0 }),
                start_time: None,
                duration: 1000.0,
                easing: Easing::Ease,
                reverse: false,
                relative: true,
                orient_to_path: false,
                on_trigger: false,
                overrides: None,
            });
        }
    });
    doc.seal();
}

/// Change motion path `path` of `block`; `field` names the coalescing key.
pub fn update_path(doc: Doc, block: &Id, path: &Id, field: &str, f: impl FnOnce(&mut MotionPath)) {
    patch_scope(doc, &format!("path{path}.{field}"), |scope| {
        if let Some(p) = find_in_mut(scope.blocks, block).and_then(|b| b.base.motion_paths.iter_mut().find(|p| &p.id == path)) {
            f(p);
        }
    });
}

pub fn remove_path(doc: Doc, block: &Id, path: &Id) {
    patch_scope(doc, "motion.remove", |scope| {
        if let Some(b) = find_in_mut(scope.blocks, block) {
            b.base.motion_paths.retain(|p| &p.id != path);
        }
    });
    doc.seal();
}

#[cfg(test)]
mod tests {
    use super::block_label;
    use scormcraft_core::schema::Block;

    fn block(v: serde_json::Value) -> Block {
        let mut b = serde_json::json!({ "id": "00000001-0000-4000-8000-000000000000", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
        b.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        serde_json::from_value(b).unwrap()
    }

    #[test]
    fn lists_name_a_block_by_what_it_says() {
        assert_eq!(block_label(&block(serde_json::json!({ "type": "text", "name": "Title", "content": { "en": "<p>Hi</p>" } }))), "Title");
        assert_eq!(block_label(&block(serde_json::json!({ "type": "text", "content": { "en": "<p>Spot <b>the</b> hazard</p>" } }))), "Spot the hazard");
        let long = block(serde_json::json!({ "type": "text", "content": { "en": "<p>Wet floors, loose cables and cluttered aisles everywhere</p>" } }));
        assert!(block_label(&long).ends_with('…') && block_label(&long).chars().count() <= 32);
        assert_eq!(block_label(&block(serde_json::json!({ "type": "shape", "shape": "rectangle" }))), "Shape");
    }

    #[test]
    fn a_block_inside_a_flow_container_is_found_by_its_id() {
        let inner = serde_json::json!({ "type": "text", "name": "Inside", "content": { "en": "<p>x</p>" } });
        let mut inner = block(inner);
        inner.base.id = scormcraft_core::Id::new();
        let id = inner.id().clone();
        let outer = block(serde_json::json!({ "type": "container", "layout": "column", "children": [] }));
        let mut outer = outer;
        if let scormcraft_core::schema::BlockKind::Container { children, .. } = &mut outer.kind {
            children.push(inner);
        }
        assert_eq!(super::object_name(&[outer.clone()], &id), "Inside");
        assert_eq!(super::object_name(&[outer], &scormcraft_core::Id::new()), "Missing object");
    }

    #[test]
    fn every_animation_in_the_example_courses_names_its_object() {
        for file in [include_str!("../../../../examples/courses/workplace-safety.json"), include_str!("../../../../examples/courses/phishing-awareness.json")] {
            let course: scormcraft_core::schema::Course = serde_json::from_str(file).unwrap();
            let mut checked = 0;
            for slide in course.slides() {
                for item in super::items(slide, None) {
                    let name = super::object_name(&slide.base.blocks, item.object());
                    assert_ne!(name, "Missing object", "slide {} object {}", slide.id(), item.object());
                    checked += 1;
                }
            }
            assert!(checked > 0);
        }
    }
}
