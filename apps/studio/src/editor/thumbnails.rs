//! The slide pane: a live thumbnail of every slide, grouped into scenes as
//! PowerPoint groups slides into sections. Drag to reorder; right-click for
//! slide commands; double-click a section name to rename it.

use std::sync::Arc;

use dioxus::prelude::*;
use scormcraft_core::limits::MAX_THUMBNAIL_OBJECTS;
use scormcraft_core::schema::expand::Expansion;
use scormcraft_core::schema::{Scene, Slide, SlideKind};
use scormcraft_core::Id;
use scormcraft_edit::Op;
use scormcraft_render::components::{Env, Stage, View};
use scormcraft_render::css::BaseUrl;

use super::a11y;
use super::actions::{self, Layout};
use super::icons::Icon;
use crate::i18n::tr;
use crate::trf;
use super::ui::Ui;
use super::Doc;

/// Thumbnail width in screen pixels; the height follows the slide size.
const THUMB_WIDTH: f64 = 140.0;

/// Thumbnails drawn before the list has said which are in view. A course can
/// have hundreds of slides, and each drawn thumbnail is a whole slide, so
/// only those scrolled into view are drawn.
pub(super) const DRAWN_AT_FIRST: usize = 8;

/// Whether a slide is too big to draw as a thumbnail: it expands to more
/// objects than any real slide. It is shown as a placeholder instead; the open
/// slide still draws in full on the canvas.
pub(super) fn is_heavy(sizes: Memo<Arc<Expansion>>, course: Signal<Arc<scormcraft_core::schema::Course>>, slide: &Slide) -> bool {
    sizes.read().slide_size(&course.read(), slide) > MAX_THUMBNAIL_OBJECTS as u64
}

fn new_slide(name: &str) -> Slide {
    serde_json::from_value(serde_json::json!({ "id": Id::new().to_string(), "name": name, "type": "content" }))
        .expect("slide template")
}

/// A new scene after the last one, holding one empty slide.
fn new_scene(number: usize) -> Scene {
    Scene {
        id: Id::new(),
        name: format!("Scene {number}"),
        description: None,
        slides: vec![new_slide("Slide 1")],
        transition: None,
        background: None,
        locked: false,
        position: None,
    }
}

/// Append a scene and open its slide.
pub fn add_scene(mut doc: Doc) {
    let n = doc.course.peek().scenes.len();
    let scene = new_scene(n + 1);
    let first = scene.slides[0].id().clone();
    if doc.edit(Op::InsertScene { index: n, scene }, None) {
        doc.slide.set(first);
    }
}

fn open_slide(mut doc: Doc, id: Id) {
    doc.slide.set(id);
    doc.select(vec![]);
}

/// The letter shown on a thumbnail for its slide type; none for content.
fn kind_badge(kind: &SlideKind) -> &'static str {
    match kind {
        SlideKind::Content => "",
        SlideKind::Quiz { .. } => "Q",
        SlideKind::QuizPool { .. } => "P",
        SlideKind::Results { .. } => "R",
    }
}

/// The slide being dragged, while a reorder is in progress.
#[derive(Clone, Copy)]
struct Dragging(Signal<Option<Id>>);

/// Where the open right-click menu is, and for which slide.
#[derive(Clone, Copy)]
struct Menu(Signal<Option<(Id, f64, f64)>>);

#[component]
pub fn Thumbnails() -> Element {
    let doc = use_context::<Doc>();
    let tenant = doc.tenant.read().clone();
    // Thumbnails always show slides at rest, whatever the canvas is doing.
    let view = use_signal(View::default);
    use_context_provider(|| Env {
        course: doc.course,
        assets: BaseUrl(crate::api::media_base(&tenant)),
        locale: doc.course.peek().metadata.language.to_string(),
        view,
        emit: Callback::new(|_| {}),
        editing: true,
    });
    // What each component expands to, worked out once for every thumbnail
    // (each `Stage` would otherwise do it itself, on every edit).
    let course = doc.course;
    let sizes = use_memo(move || Arc::new(Expansion::of(&course.read())));
    use_context_provider(move || sizes);
    use_context_provider(|| Dragging(Signal::new(None)));
    let mut menu = use_context_provider(|| Menu(Signal::new(None)));
    let course = doc.course.read().clone();
    let current = doc.slide.read().clone();
    // Slides are numbered through the whole course, as in PowerPoint.
    let mut next = 0;
    let sections: Vec<(Scene, Vec<usize>)> = course
        .scenes
        .iter()
        .map(|scene| {
            let numbers = scene.slides.iter().map(|_| { next += 1; next }).collect();
            (scene.clone(), numbers)
        })
        .collect();

    rsx! {
        nav { class: "thumbs", "aria-label": tr("Slides"), onclick: move |_| menu.0.set(None),
            for (scene, numbers) in sections {
                SectionHeader { key: "{scene.id}", scene: scene.clone() }
                ol { class: "thumbs-list",
                    for (i, (slide, number)) in scene.slides.iter().zip(numbers).enumerate() {
                        Thumb { key: "{slide.id()}", slide: slide.clone(), scene: scene.id.clone(), index: i, last: i + 1 == scene.slides.len(), number, selected: slide.id() == &current }
                    }
                }
            }
            SlideMenu {}
        }
    }
}

/// A scene shown as a section: its name and slide count.
#[component]
fn SectionHeader(scene: Scene) -> Element {
    let doc = use_context::<Doc>();
    let mut renaming = use_signal(|| false);
    let id = scene.id.clone();
    rsx! {
        div { class: "thumbs-section",
            if renaming() {
                RenameField {
                    value: scene.name.clone(),
                    on_done: move |name: Option<String>| {
                        if let Some(name) = name { doc.edit(Op::RenameScene { id: id.clone(), name }, None); }
                        renaming.set(false);
                    },
                }
            } else {
                button {
                    r#type: "button",
                    class: "thumbs-section-name",
                    title: tr("Double-click, or press Enter, to rename"),
                    ondoubleclick: move |_| renaming.set(true),
                    onkeydown: move |e| if a11y::activates(&e) || e.key() == Key::F2 {
                        e.prevent_default();
                        renaming.set(true);
                    },
                    "▾ {scene.name}"
                }
                span { class: "thumbs-section-count", "({scene.slides.len()})" }
            }
        }
    }
}

#[component]
fn Thumb(slide: Slide, scene: Id, index: usize, last: bool, number: usize, selected: bool) -> Element {
    let doc = use_context::<Doc>();
    let mut dragging = use_context::<Dragging>().0;
    let mut menu = use_context::<Menu>().0;
    let mut drop_here = use_signal(|| false);
    let mut in_view = use_signal(|| number <= DRAWN_AT_FIRST);
    let sizes = use_context::<Memo<Arc<Expansion>>>();
    let heavy = use_memo(use_reactive!(|slide| is_heavy(sizes, doc.course, &slide)));
    let stage = doc.course.read().stage_size;
    let scale = THUMB_WIDTH / stage.width as f64;
    let height = stage.height as f64 * scale;
    let id = slide.id().clone();
    let badge = kind_badge(&slide.kind);
    let layers = slide.base.layers.len();
    let (open_id, drag_id, menu_id, key_id) = (id.clone(), id.clone(), id.clone(), id.clone());
    let (frame_id, anchor_id) = (format!("thumb-{id}"), format!("thumb-{id}"));
    let scene_id = scene.clone();
    let mut class = String::from("thumb");
    if selected { class.push_str(" selected"); }
    if drop_here() { class.push_str(" drop"); }

    rsx! {
        li {
            class: "{class}",
            draggable: "true",
            ondragstart: move |_| dragging.set(Some(drag_id.clone())),
            ondragend: move |_| dragging.set(None),
            ondragover: move |e| { e.prevent_default(); drop_here.set(true); },
            ondragleave: move |_| drop_here.set(false),
            ondrop: move |e| {
                e.prevent_default();
                drop_here.set(false);
                if let Some(moving) = dragging.take() {
                    if moving != slide.base.id {
                        doc.edit(Op::MoveSlide { id: moving, scene: scene.clone(), index }, None);
                    }
                }
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                open_slide(doc, menu_id.clone());
                let p = e.client_coordinates();
                menu.set(Some((menu_id.clone(), p.x, p.y)));
            },
            span { class: "thumb-number", "{number}" }
            button {
                r#type: "button",
                class: "thumb-frame",
                id: "{frame_id}",
                "aria-label": trf!("Slide {number}: {name}", number = number, name = slide.base.name),
                "aria-current": if selected { "true" } else { "false" },
                "aria-keyshortcuts": "Alt+ArrowUp Alt+ArrowDown Shift+F10",
                title: "{slide.base.name}",
                style: "width:{THUMB_WIDTH}px;height:{height}px;",
                onclick: move |_| open_slide(doc, open_id.clone()),
                onvisible: move |e| {
                    if let Ok(now) = e.is_intersecting() {
                        if now != in_view() {
                            in_view.set(now);
                        }
                    }
                },
                onkeydown: move |e: KeyboardEvent| {
                    let (id, scene, anchor) = (key_id.clone(), scene_id.clone(), anchor_id.clone());
                    let alt = e.modifiers().alt();
                    match e.key() {
                        // Move the slide earlier or later in its scene.
                        Key::ArrowUp if alt && index > 0 => {
                            e.prevent_default();
                            doc.edit(Op::MoveSlide { id, scene, index: index - 1 }, None);
                        }
                        Key::ArrowDown if alt && !last => {
                            e.prevent_default();
                            doc.edit(Op::MoveSlide { id, scene, index: index + 1 }, None);
                        }
                        // The slide menu, where the pointer would right-click.
                        Key::ContextMenu => {
                            e.prevent_default();
                            spawn(async move {
                                let (x, y) = a11y::anchor_of(&anchor).await;
                                open_slide(doc, id.clone());
                                menu.set(Some((id, x, y)));
                            });
                        }
                        // Delete or Backspace deletes the slide, as in PowerPoint.
                        Key::Delete | Key::Backspace => {
                            e.prevent_default();
                            e.stop_propagation();
                            open_slide(doc, id);
                            actions::delete_slide(doc);
                        }
                        Key::Character(c) if (e.modifiers().meta() || e.modifiers().ctrl()) && c.eq_ignore_ascii_case("d") => {
                            e.prevent_default();
                            e.stop_propagation();
                            open_slide(doc, id);
                            actions::duplicate_slide(doc);
                        }
                        Key::F10 if e.modifiers().shift() => {
                            e.prevent_default();
                            spawn(async move {
                                let (x, y) = a11y::anchor_of(&anchor).await;
                                open_slide(doc, id.clone());
                                menu.set(Some((id, x, y)));
                            });
                        }
                        _ => {}
                    }
                },
                div { class: "thumb-stage", style: "transform:scale({scale});width:{stage.width}px;height:{stage.height}px;",
                    if heavy() && !selected {
                        div { class: "thumb-heavy", title: tr("Too large to preview here"), span { "{slide.base.name}" } }
                    } else if in_view() || selected {
                        Stage { slide_id: id.clone() }
                    }
                }
                if !badge.is_empty() { span { class: "thumb-badge", "{badge}" } }
                if layers > 0 {
                    span { class: "thumb-layers", title: trf!("{count} layer(s)", count = layers), Icon { name: "layers", size: 11 } "{layers}" }
                }
            }
        }
    }
}

/// The right-click menu of slide commands.
#[component]
fn SlideMenu() -> Element {
    let menu = use_context::<Menu>().0;
    let mut renaming = use_signal(|| None::<Id>);
    let rename_target = renaming();
    let Some((id, x, y)) = menu() else {
        return match rename_target {
            Some(target) => rsx! { RenameSlideDialog { slide: target, on_close: move |_| renaming.set(None) } },
            None => rsx! {},
        };
    };
    rsx! { SlideMenuList { id, x, y, menu, renaming } }
}

/// The open menu. A component of its own so focus goes to the menu when it
/// opens and back to the slide when it closes.
#[component]
fn SlideMenuList(id: Id, x: f64, y: f64, menu: Signal<Option<(Id, f64, f64)>>, renaming: Signal<Option<Id>>) -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let dom_id = use_hook(|| a11y::next_id("slide-menu"));
    let opener = a11y::use_return_focus();
    let mut close = move || menu.set(None);
    let rename_id = id.clone();
    rsx! {
        div {
            id: "{dom_id}",
            class: "context-menu",
            role: "menu",
            "aria-label": tr("Slide commands"),
            style: "left:{x}px;top:{y}px;",
            onmounted: {
                let dom_id = dom_id.clone();
                move |_| a11y::menu_keys(&dom_id, &opener)
            },
            onclick: move |e| e.stop_propagation(),
            onkeydown: move |e| {
                // The arrows move between items; they are not for the page behind.
                e.stop_propagation();
                if e.key() == Key::Escape {
                    close();
                }
            },
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); actions::new_slide(doc, Layout::TitleAndContent) }, {tr("New Slide")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); actions::duplicate_slide(doc) }, {tr("Duplicate Slide")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); actions::delete_slide(doc) }, {tr("Delete Slide")} }
            hr {}
            button { r#type: "button", role: "menuitem", onclick: {
                let id = id.clone();
                move |_| {
                    close();
                    let mut d = doc;
                    d.slide.set(id.clone());
                    super::designs::open(ui);
                }
            }, {tr("Change Design…")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); renaming.set(Some(rename_id.clone())) }, {tr("Rename Slide…")} }
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); ui.slide_props.set(Some(id.clone())) }, {tr("Slide Properties…")} }
            hr {}
            button { r#type: "button", role: "menuitem", onclick: move |_| { close(); ui.story.set(true) }, {tr("Story View")} }
        }
    }
}

/// A small dialog to rename a slide.
#[component]
fn RenameSlideDialog(slide: Id, on_close: EventHandler<()>) -> Element {
    let doc = use_context::<Doc>();
    a11y::use_return_focus();
    let Some(current) = doc.course.read().find_slide(&slide).cloned() else { return rsx! {} };
    rsx! {
        div { class: "dialog-backdrop",
            div { class: "dialog", role: "dialog", "aria-modal": "true", "aria-label": tr("Rename slide"),
                div { class: "dialog-title", {tr("Rename Slide")} }
                RenameField {
                    value: current.base.name.clone(),
                    on_done: move |name: Option<String>| {
                        if let Some(name) = name {
                            let mut s = current.clone();
                            s.base.name = name;
                            doc.edit(Op::ReplaceSlide { slide: s }, None);
                        }
                        on_close.call(());
                    },
                }
            }
        }
    }
}

/// Focus the text field `id` and select what it says.
fn select_input(id: &str) {
    crate::page::select_text(&format!("#{id}"));
}

/// An inline text field: Enter or blur commits, Escape cancels.
#[component]
pub fn RenameField(value: String, on_done: EventHandler<Option<String>>) -> Element {
    let mut text = use_signal(|| value.clone());
    let dom_id = use_hook(|| super::a11y::next_id("rename"));
    let commit = move || {
        let t = text().trim().to_owned();
        on_done.call(if t.is_empty() { None } else { Some(t) });
    };
    rsx! {
        input {
            id: "{dom_id}",
            class: "studio-rename",
            r#type: "text",
            value: "{text}",
            // `autofocus` only works on page load, so focus it, with the
            // name selected, when it appears. A moment later: a menu that
            // opened it hands focus back to where it was as it closes, and
            // would take it straight away again.
            onmounted: {
                let dom_id = dom_id.clone();
                move |_| {
                    let dom_id = dom_id.clone();
                    spawn(async move {
                        scormcraft_platform::sleep(30).await;
                        select_input(&dom_id);
                    });
                }
            },
            "aria-label": tr("Name"),
            oninput: move |e| text.set(e.value()),
            onkeydown: move |e| {
                e.stop_propagation();
                match e.key() {
                    Key::Enter => commit(),
                    Key::Escape => on_done.call(None),
                    _ => {}
                }
            },
            onblur: move |_| commit(),
        }
    }
}
