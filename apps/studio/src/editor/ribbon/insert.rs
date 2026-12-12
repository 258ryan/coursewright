//! Insert tools: text, shapes, pictures, media and interactive elements.

use dioxus::prelude::*;
use scormcraft_core::schema::{ContainerLayout, Size};
use scormcraft_core::MediaSrc;

use super::home::SHAPES;
use super::{MenuItem, Popover, Tool, ToolUpload};
use crate::editor::actions::{self, Layout};
use crate::editor::Doc;
use crate::i18n::tr;
use crate::trf;

/// Upload the chosen file and insert it as an image, video or audio block
/// (by its media type), at its own size capped for images.
pub async fn upload_and_insert(doc: Doc, e: FormEvent) {
    let Some(file) = e.files().into_iter().next() else { return };
    let mime = file.content_type().unwrap_or_else(|| "application/octet-stream".into());
    let Ok(bytes) = file.read_bytes().await else { return };
    let tenant = doc.tenant.peek().clone();
    match crate::api::upload_asset(&tenant, &file.name(), &mime, bytes.to_vec()).await {
        Ok(asset) => {
            let Ok(src) = MediaSrc::try_from(asset.path.to_string()) else { return };
            let size = if mime.starts_with("image/") {
                let (w, h) = asset.dimensions.map(|d| (d.width, d.height)).unwrap_or((actions::IMAGE_SIZE.width, actions::IMAGE_SIZE.height));
                Size { width: w.min(actions::IMAGE_MAX.width), height: h.min(actions::IMAGE_MAX.height) }
            } else {
                actions::MEDIA_SIZE
            };
            actions::insert_block(doc, actions::media_kind(&mime, src), size);
        }
        Err(err) => {
            let mut last_error = doc.last_error;
            last_error.set(Some(trf!("Upload failed: {error}", error = err.describe())))
        }
    }
}

/// The insert tools. `compact` (while something is selected, so the
/// formatting tools have the room) folds them into one Insert menu, all but
/// the file pickers: a menu closes on click, which would take the picker
/// with it before a file is chosen.
#[component]
pub fn InsertTools(compact: Option<bool>) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<crate::editor::ui::Ui>();
    let locale = doc.course.read().metadata.language.to_string();
    let (l1, l2, l3, l4) = (locale.clone(), locale.clone(), locale.clone(), locale);
    // Wrapping needs a selection; the click re-checks that the blocks share a parent.
    let can_wrap = !doc.selection.read().is_empty();
    if compact.unwrap_or(false) {
        return rsx! {
            div { class: "tool-cluster", role: "group", "aria-label": tr("Insert"),
                Popover { icon: "add", label: tr("Insert"), title: tr("Insert text, shapes, buttons, interactions or a question"),
                    div { class: "popover-grid",
                        MenuItem { icon: "text", label: tr("Text box"), onclick: move |_| actions::insert_block(doc, actions::new_text(&l1, "<p>New text</p>", actions::TEXT_FONT_SIZE), actions::TEXT_SIZE) }
                        MenuItem { icon: "button", label: tr("Button"), onclick: move |_| actions::insert_block(doc, actions::new_button(&l2), actions::BUTTON_SIZE) }
                        MenuItem { icon: "hotspot", label: tr("Hotspot"), onclick: move |_| actions::insert_block(doc, actions::new_hotspot(), actions::HOTSPOT_SIZE) }
                        for (kind, icon, label) in SHAPES {
                            MenuItem { key: "{icon}", icon: icon, label: tr(label), onclick: move |_| actions::insert_block(doc, actions::new_shape(kind), actions::SHAPE_SIZE) }
                        }
                        MenuItem { icon: "layout-row", label: tr("Row"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Row) }
                        MenuItem { icon: "layout-column", label: tr("Column"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Column) }
                        MenuItem { icon: "layout-grid", label: tr("Grid"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Grid) }
                        MenuItem { icon: "layout-row", label: tr("Wrap selection in row"), disabled: !can_wrap, onclick: move |_| actions::wrap_selection(doc, ContainerLayout::Row) }
                        MenuItem { icon: "layout-column", label: tr("Wrap selection in column"), disabled: !can_wrap, onclick: move |_| actions::wrap_selection(doc, ContainerLayout::Column) }
                        MenuItem { icon: "add", label: tr("Slider"), onclick: move |_| actions::insert_block(doc, actions::new_slider(&l3), actions::SLIDER_SIZE) }
                        MenuItem { icon: "circle", label: tr("Dial"), onclick: move |_| actions::insert_block(doc, actions::new_dial(), actions::DIAL_SIZE) }
                        MenuItem { icon: "question", label: tr("Info marker"), onclick: move |_| actions::insert_block(doc, actions::new_marker(&l4), actions::MARKER_SIZE) }
                        MenuItem { icon: "media", label: tr("Embed"), onclick: move |_| actions::insert_block(doc, actions::new_embed(), actions::EMBED_SIZE) }
                        MenuItem { icon: "question", label: tr("Multiple choice slide"), onclick: move |_| actions::new_slide(doc, Layout::MultipleChoice) }
                        MenuItem { icon: "check", label: tr("True or false slide"), onclick: move |_| actions::new_slide(doc, Layout::TrueFalse) }
                        MenuItem { icon: "question", label: tr("Matching slide"), onclick: move |_| actions::new_slide(doc, Layout::Matching) }
                        MenuItem { icon: "text", label: tr("Fill in the blank slide"), onclick: move |_| actions::new_slide(doc, Layout::FillInBlank) }
                        MenuItem { icon: "question", label: tr("Number answer slide"), onclick: move |_| actions::new_slide(doc, Layout::Numeric) }
                        MenuItem { icon: "question", label: tr("Put in order slide"), onclick: move |_| actions::new_slide(doc, Layout::Sequence) }
                        MenuItem { icon: "hotspot", label: tr("Drag and drop slide"), onclick: move |_| actions::new_slide(doc, Layout::DragDrop) }
                        MenuItem { icon: "scene", label: tr("Question pool from slides…"), onclick: move |_| { let mut ui = ui; ui.pool_dialog.set(true) } }
                    }
                }
                ToolUpload { icon: "picture", title: tr("Add a picture"), accept: "image/*", on_pick: move |e| upload_and_insert(doc, e) }
                ToolUpload { icon: "media", title: tr("Add video or audio"), accept: "video/*,audio/*", on_pick: move |e| upload_and_insert(doc, e) }
                ComponentsMenu {}
            }
        };
    }
    rsx! {
        div { class: "tool-cluster", role: "group", "aria-label": tr("Insert"),
            Tool { icon: "text", label: tr("Text"), title: tr("Add a text box"), onclick: move |_| actions::insert_block(doc, actions::new_text(&l1, "<p>New text</p>", actions::TEXT_FONT_SIZE), actions::TEXT_SIZE) }
            Popover { icon: "shapes", title: tr("Add a shape"),
                div { class: "popover-grid",
                    for (kind, icon, label) in SHAPES {
                        MenuItem { key: "{icon}", icon: icon, label: tr(label), onclick: move |_| actions::insert_block(doc, actions::new_shape(kind), actions::SHAPE_SIZE) }
                    }
                }
            }
            ToolUpload { icon: "picture", title: tr("Add a picture"), accept: "image/*", on_pick: move |e| upload_and_insert(doc, e) }
            ToolUpload { icon: "media", title: tr("Add video or audio"), accept: "video/*,audio/*", on_pick: move |e| upload_and_insert(doc, e) }
            Popover { icon: "layout-row", title: tr("Add a row, column or grid, or wrap the selection in one"),
                MenuItem { icon: "layout-row", label: tr("Row"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Row) }
                MenuItem { icon: "layout-column", label: tr("Column"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Column) }
                MenuItem { icon: "layout-grid", label: tr("Grid"), onclick: move |_| actions::insert_container(doc, ContainerLayout::Grid) }
                MenuItem { icon: "layout-row", label: tr("Wrap selection in row"), disabled: !can_wrap, onclick: move |_| actions::wrap_selection(doc, ContainerLayout::Row) }
                MenuItem { icon: "layout-column", label: tr("Wrap selection in column"), disabled: !can_wrap, onclick: move |_| actions::wrap_selection(doc, ContainerLayout::Column) }
            }
            Tool { icon: "button", title: tr("Add a button"), onclick: move |_| actions::insert_block(doc, actions::new_button(&l2), actions::BUTTON_SIZE) }
            Tool { icon: "hotspot", title: tr("Add a hotspot: a clickable area for triggers"), onclick: move |_| actions::insert_block(doc, actions::new_hotspot(), actions::HOTSPOT_SIZE) }
            Popover { icon: "add", label: tr("Interactive"), title: tr("Add a slider, dial, info marker or embed"),
                MenuItem { icon: "add", label: tr("Slider"), onclick: move |_| actions::insert_block(doc, actions::new_slider(&l3), actions::SLIDER_SIZE) }
                MenuItem { icon: "circle", label: tr("Dial"), onclick: move |_| actions::insert_block(doc, actions::new_dial(), actions::DIAL_SIZE) }
                MenuItem { icon: "question", label: tr("Info marker"), onclick: move |_| actions::insert_block(doc, actions::new_marker(&l4), actions::MARKER_SIZE) }
                MenuItem { icon: "media", label: tr("Embed"), onclick: move |_| actions::insert_block(doc, actions::new_embed(), actions::EMBED_SIZE) }
            }
            Popover { icon: "question", label: tr("Quiz"), title: tr("Add a question slide"),
                MenuItem { icon: "question", label: tr("Multiple choice"), onclick: move |_| actions::new_slide(doc, Layout::MultipleChoice) }
                MenuItem { icon: "check", label: tr("True or false"), onclick: move |_| actions::new_slide(doc, Layout::TrueFalse) }
                MenuItem { icon: "question", label: tr("Matching"), onclick: move |_| actions::new_slide(doc, Layout::Matching) }
                MenuItem { icon: "text", label: tr("Fill in the blank"), onclick: move |_| actions::new_slide(doc, Layout::FillInBlank) }
                MenuItem { icon: "question", label: tr("Number answer"), onclick: move |_| actions::new_slide(doc, Layout::Numeric) }
                MenuItem { icon: "question", label: tr("Put in order"), onclick: move |_| actions::new_slide(doc, Layout::Sequence) }
                MenuItem { icon: "hotspot", label: tr("Drag and drop"), onclick: move |_| actions::new_slide(doc, Layout::DragDrop) }
                MenuItem { icon: "scene", label: tr("Question pool from slides…"), onclick: move |_| { let mut ui = ui; ui.pool_dialog.set(true) } }
            }
            ComponentsMenu {}
        }
    }
}

/// The course's components, to add one to the slide. Shown once there is
/// one; a component nothing uses can be deleted here.
#[component]
pub(super) fn ComponentsMenu() -> Element {
    let doc = use_context::<Doc>();
    let list: Vec<(scormcraft_core::Id, String, usize)> = {
        let course = doc.course.read();
        course.components.iter().map(|c| (c.id.clone(), c.name.clone(), crate::editor::components::uses(&course, &c.id))).collect()
    };
    if list.is_empty() {
        return rsx! {};
    }
    rsx! {
        Popover { icon: "duplicate", label: tr("Components"), title: tr("Add one of the course's components"),
            for (id, name, uses) in list {
                MenuItem { key: "{id}", icon: "duplicate", label: "{name}", hint: trf!("{uses} in use", uses = uses), onclick: { let id = id.clone(); move |_| actions::insert_component(doc, &id) } }
                if uses == 0 {
                    MenuItem { key: "del-{id}", icon: "delete", label: trf!("Delete {name}", name = name), onclick: { let id = id.clone(); move |_| actions::delete_component(doc, &id) } }
                }
            }
        }
    }
}
