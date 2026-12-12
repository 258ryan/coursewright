//! The Objects list in the Layers pane, as in a design tool: every block on
//! the layer being edited, front first, with its children indented under it.
//! Click to select (⌘ or Shift adds), drag a row onto another to restack it
//! (or ⌥↑ / ⌥↓), double-click or F2 to rename, and the eye and lock hide or
//! lock it.

use super::stack;
use scormcraft_core::schema::Course;
use dioxus::prelude::*;
use scormcraft_core::schema::{Block, BlockKind};
use scormcraft_core::Id;
use scormcraft_edit::{Op, Parent};

use super::effects::{block_icon, block_label};
use super::icons::Icon;
use super::layers;
use super::thumbnails::RenameField;
use super::Doc;
use crate::i18n::tr;
use crate::trf;

/// One row: a block, where it sits, and how deep it is.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    block: Block,
    parent: Parent,
    index: usize,
    len: usize,
    depth: usize,
}

fn children(b: &Block) -> Option<&Vec<Block>> {
    match &b.kind {
        BlockKind::Group { children } | BlockKind::Container { children, .. } => Some(children),
        BlockKind::ScrollPanel { inner_blocks, .. } => Some(inner_blocks),
        _ => None,
    }
}

/// `list` front first (the last block is drawn on top), each followed by
/// its children.
fn rows(course: &Course, list: &[Block], parent: &Parent, depth: usize, out: &mut Vec<Row>) {
    for (index, block) in stack::painted(course, parent, list).into_iter().enumerate().rev() {
        out.push(Row { block: block.clone(), parent: parent.clone(), index, len: list.len(), depth });
        if let Some(kids) = children(block) {
            rows(course, kids, &Parent::Block(block.id().clone()), depth + 1, out);
        }
    }
}

/// Move `id` to `index` among its siblings, back to front, as one undo step.
fn restack(doc: Doc, id: Id, index: usize) {
    let op = stack::restack(&doc.course.peek(), &id, index);
    if let Some(op) = op {
        doc.edit(op, None);
        doc.seal();
    }
}

/// Change one of `id`'s own fields, as one undo step.
fn patch(doc: Doc, id: &Id, f: impl FnOnce(&mut Block)) {
    let Some(mut b) = scormcraft_edit::find_block(&doc.course.peek(), id).cloned() else { return };
    f(&mut b);
    doc.edit(Op::ReplaceBlock { block: b }, None);
    doc.seal();
}

#[component]
pub fn ObjectsList() -> Element {
    let doc = use_context::<Doc>();
    let dragging = use_signal(|| None::<(Id, Parent)>);
    let Some(slide) = doc.current_slide() else { return rsx! {} };
    let active = doc.active_layer();
    let parent = layers::parent_of(slide.id(), active.as_ref());
    let mut list = Vec::new();
    rows(&doc.course.read(), layers::edit_blocks(&slide, active.as_ref()), &parent, 0, &mut list);
    let selection = doc.selection.read().clone();
    rsx! {
        div { class: "pane-subtitle", {tr("Objects")} }
        if list.is_empty() {
            p { class: "layers-hint", {tr("Nothing on this layer yet.")} }
        }
        ol { class: "layers-list objects-list", "aria-label": tr("Objects, front first"),
            for row in list {
                ObjectRow { key: "{row.block.id()}", selected: selection.contains(row.block.id()), row, dragging }
            }
        }
    }
}

#[component]
fn ObjectRow(row: Row, selected: bool, dragging: Signal<Option<(Id, Parent)>>) -> Element {
    let doc = use_context::<Doc>();
    let mut renaming = use_signal(|| false);
    let mut over = use_signal(|| false);
    let mut dragging = dragging;
    let id = row.block.id().clone();
    let (visible, locked) = (row.block.base.visible, row.block.base.locked);
    let label = block_label(&row.block);
    let mut class = String::from("layer-row object-row");
    if selected {
        class.push_str(" active");
    }
    if over() {
        class.push_str(" drop");
    }
    let indent = format!("padding-left: {}px", 4 + row.depth * 16);
    let (eye_id, lock_id, rename_id, pick_id, key_id, drag_id, drop_id) =
        (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let (drag_parent, over_parent, drop_parent) = (row.parent.clone(), row.parent.clone(), row.parent.clone());
    let (index, len) = (row.index, row.len);
    rsx! {
        li {
            class: "{class}",
            style: "{indent}",
            "data-depth": "{row.depth}",
            draggable: if renaming() { "false" } else { "true" },
            ondragstart: move |_| dragging.set(Some((drag_id.clone(), drag_parent.clone()))),
            ondragend: move |_| dragging.set(None),
            // Only among siblings: restacking never moves a block into
            // another container.
            ondragover: move |e| {
                if dragging.peek().as_ref().is_some_and(|(d, p)| p == &over_parent && d != &drop_id) {
                    e.prevent_default();
                    over.set(true);
                }
            },
            ondragleave: move |_| over.set(false),
            ondrop: move |e| {
                e.prevent_default();
                over.set(false);
                if let Some((moving, p)) = dragging.take() {
                    if p == drop_parent && moving != key_id {
                        restack(doc, moving, index);
                    }
                }
            },
            button {
                r#type: "button",
                class: if visible { "layer-eye on" } else { "layer-eye" },
                title: if visible { tr("Shown when the slide plays. Click to hide it") } else { tr("Hidden when the slide plays. Click to show it") },
                "aria-label": trf!("Show {label}", label = label),
                "aria-pressed": if visible { "true" } else { "false" },
                onclick: move |_| patch(doc, &eye_id, |b| b.base.visible = !visible),
                Icon { name: if visible { "eye" } else { "eye-off" }, size: 16 }
            }
            if renaming() {
                RenameField {
                    value: row.block.base.name.clone().unwrap_or_default(),
                    on_done: move |name: Option<String>| {
                        if let Some(name) = name {
                            let name = name.trim().to_owned();
                            patch(doc, &rename_id, |b| b.base.name = (!name.is_empty()).then_some(name));
                        }
                        renaming.set(false);
                    },
                }
            } else {
                button {
                    r#type: "button",
                    class: "layer-name",
                    title: tr("Click to select, drag to restack, double-click or press F2 to rename"),
                    "aria-pressed": if selected { "true" } else { "false" },
                    onclick: move |e| {
                        let m = e.modifiers();
                        let mut sel = doc.selection.peek().clone();
                        if m.meta() || m.ctrl() || m.shift() {
                            if let Some(i) = sel.iter().position(|x| x == &pick_id) {
                                sel.remove(i);
                            } else {
                                sel.push(pick_id.clone());
                            }
                            doc.select(sel);
                        } else {
                            doc.select(vec![pick_id.clone()]);
                        }
                    },
                    ondoubleclick: move |_| renaming.set(true),
                    onkeydown: move |e| match e.key() {
                        Key::F2 => {
                            e.prevent_default();
                            renaming.set(true);
                        }
                        // ⌥↑ brings it forward, ⌥↓ sends it back.
                        Key::ArrowUp if e.modifiers().alt() && index + 1 < len => {
                            e.prevent_default();
                            restack(doc, id.clone(), index + 1);
                        }
                        Key::ArrowDown if e.modifiers().alt() && index > 0 => {
                            e.prevent_default();
                            restack(doc, id.clone(), index - 1);
                        }
                        _ => {}
                    },
                    Icon { name: block_icon(&row.block), size: 16 }
                    span { "{label}" }
                }
            }
            button {
                r#type: "button",
                class: if locked { "layer-eye on" } else { "layer-eye" },
                title: if locked { tr("Unlock") } else { tr("Lock") },
                "aria-label": trf!("Lock {label}", label = label),
                "aria-pressed": if locked { "true" } else { "false" },
                onclick: move |_| patch(doc, &lock_id, |b| b.base.locked = !locked),
                Icon { name: if locked { "lock" } else { "unlock" }, size: 16 }
            }
        }
    }
}
