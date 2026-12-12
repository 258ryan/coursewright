//! The Classic skin's editor chrome, laid out like an Office app: a title bar
//! with a quick-access toolbar, a File button and a strip of tabs, a ribbon of
//! labelled groups, a strip of open views, and a docked side panel. What each
//! button does is in `commands.rs`; this file draws it and runs it.
//!
//! The panels in the dock are the same components the floating layouts use,
//! in a different container, so they work exactly as before.

use scormcraft_core::schema::SlideKind;
use std::collections::HashMap;
use std::rc::Rc;

use dioxus::prelude::*;

use super::commands::{self, Btn, Cmd, Content, Entry, Item, Menu, State, TabId, Widget};
use super::{design, format, gallery, home, insert, topbar, transitions, Group};
use crate::editor::icons::Icon;
use crate::editor::statusbar::SaveText;
use crate::editor::ui::{Ui, Zoom};
use crate::editor::{actions, animation_pane, designs, inspector, masters, review, thumbnails, triggers, Doc, MenuItem, PopoverMenu};
use crate::Route;
use crate::i18n::tr;
use crate::trf;

/// Whether the active skin uses the Office-style ribbon layout.
pub fn is_office() -> bool {
    crate::skin::store::layout() == crate::skin::Layout::Ribbon
}

/// What the buttons need to know, read from the editor's signals (so the
/// caller redraws when any of it changes).
fn state(doc: Doc, ui: Ui) -> State {
    let h = doc.history.read();
    State {
        selected: !doc.selection.read().is_empty(),
        can_paste: !ui.clipboard.read().is_empty(),
        can_undo: h.can_undo(),
        can_redo: h.can_redo(),
        notes: (ui.notes)(),
        timeline: (ui.timeline)(),
        layers: (ui.layers_pane)(),
        properties: (ui.format_pane)(),
        triggers: (ui.triggers_pane)(),
        animations: (ui.animation_pane)(),
        review: (ui.review_pane)(),
        story: (ui.story)(),
        phone: (ui.phone_view)(),
        snap_guides: (ui.snap_guides)(),
        grid: (ui.grid_show)(),
        grid_snap: (ui.grid_snap)(),
        fit: (ui.zoom)() == Zoom::Fit,
    }
}

/// Run a command. Every [`Cmd`] is handled here (the match has no catch-all,
/// so a new command can't be added without a behaviour).
pub fn run(cmd: Cmd, mut doc: Doc, mut ui: Ui) {
    let locale = doc.course.peek().metadata.language.to_string();
    match cmd {
        Cmd::Save => {
            spawn(doc.save_now());
        }
        Cmd::Undo => doc.undo(),
        Cmd::Redo => doc.redo(),
        Cmd::Paste => actions::paste(ui, doc),
        Cmd::Cut => actions::cut(ui, doc),
        Cmd::Copy => actions::copy(ui, doc),
        Cmd::Duplicate => actions::duplicate(doc),
        Cmd::DeleteSelected => actions::delete_selected(doc),
        Cmd::NewSlide(layout) => actions::new_slide(doc, layout),
        Cmd::NewScene => thumbnails::add_scene(doc),
        Cmd::DuplicateSlide => actions::duplicate_slide(doc),
        Cmd::DeleteSlide => actions::delete_slide(doc),
        Cmd::SlideProperties => {
            let id = doc.slide.peek().clone();
            ui.slide_props.set(Some(id));
        }
        Cmd::ChangeDesign => designs::open(ui),
        Cmd::MakeMaster => {
            let id = doc.slide.peek().clone();
            masters::make_master(doc, &id);
        }
        Cmd::Variables => ui.variables_dialog.set(true),
        Cmd::Voiceover => ui.voiceover.set(true),
        Cmd::InsertText => actions::insert_block(doc, actions::new_text(&locale, "<p>New text</p>", actions::TEXT_FONT_SIZE), actions::TEXT_SIZE),
        Cmd::InsertShape(kind) => actions::insert_block(doc, actions::new_shape(kind), actions::SHAPE_SIZE),
        Cmd::InsertButton => actions::insert_block(doc, actions::new_button(&locale), actions::BUTTON_SIZE),
        Cmd::InsertHotspot => actions::insert_block(doc, actions::new_hotspot(), actions::HOTSPOT_SIZE),
        Cmd::InsertSlider => actions::insert_block(doc, actions::new_slider(&locale), actions::SLIDER_SIZE),
        Cmd::InsertDial => actions::insert_block(doc, actions::new_dial(), actions::DIAL_SIZE),
        Cmd::InsertMarker => actions::insert_block(doc, actions::new_marker(&locale), actions::MARKER_SIZE),
        Cmd::InsertEmbed => actions::insert_block(doc, actions::new_embed(), actions::EMBED_SIZE),
        Cmd::InsertContainer(layout) => actions::insert_container(doc, layout),
        Cmd::WrapSelection(layout) => actions::wrap_selection(doc, layout),
        Cmd::QuestionPool => ui.pool_dialog.set(true),
        Cmd::Preview => {
            ui.preview_from.set(Some(doc.slide.peek().clone()));
            doc.previewing.set(true);
        }
        Cmd::Present => {
            ui.preview_from.set(None);
            doc.previewing.set(true);
        }
        Cmd::Export => {
            ui.backstage_page.set("export");
            ui.backstage.set(true);
        }
        Cmd::NormalView => ui.story.set(false),
        Cmd::StoryView => ui.story.set(true),
        Cmd::PhoneView(on) => ui.phone_view.set(on),
        Cmd::ToggleNotes => ui.notes.toggle(),
        Cmd::ToggleTimeline => ui.timeline.toggle(),
        Cmd::ToggleLayers => ui.layers_pane.toggle(),
        Cmd::ToggleProperties => ui.format_pane.toggle(),
        Cmd::ToggleTriggers => triggers::toggle_pane(ui),
        Cmd::ToggleAnimations => ui.animation_pane.toggle(),
        Cmd::ToggleReview => ui.review_pane.toggle(),
        Cmd::ToggleSnapGuides => ui.snap_guides.toggle(),
        Cmd::ToggleGrid => ui.grid_show.toggle(),
        Cmd::ToggleGridSnap => ui.grid_snap.toggle(),
        Cmd::ZoomIn => ui.step_zoom(true),
        Cmd::ZoomOut => ui.step_zoom(false),
        Cmd::ZoomFit => ui.zoom.set(Zoom::Fit),
        Cmd::Appearance => crate::skin::store::open_appearance(),
        // A link: the button is an anchor and the browser opens it.
        Cmd::Help(_) => {}
        Cmd::About => ui.about_dialog.set(true),
    }
}

/// Everything above the slide: title bar, tabs and the open ribbon tab.
#[component]
pub fn OfficeTop() -> Element {
    rsx! {
        div { class: "ribbon office-top",
            TitleBar {}
            TabStrip {}
            RibbonBody {}
        }
    }
}

// ---------------------------------------------------------------------------
// Title bar
// ---------------------------------------------------------------------------

#[component]
fn QatButton(icon: String, tip: String, cmd: Cmd) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let st = state(doc, ui);
    rsx! {
        button { r#type: "button", class: "qat-button", title: "{tip}", "aria-label": "{tip}", disabled: !cmd.enabled(&st), onclick: move |_| run(cmd, doc, ui),
            Icon { name: icon, size: 16 }
        }
    }
}

#[component]
fn TitleBar() -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let nav = navigator();
    let mut more = use_signal(|| false);
    rsx! {
        header { class: "titlebar",
            div { class: "titlebar-left",
                Link { class: "titlebar-brand", to: Route::Library {}, title: tr("All courses"), "aria-label": tr("All courses"),
                    span { class: "brand-mark", "aria-hidden": "true" }
                }
                div { class: "qat", role: "toolbar", "aria-label": tr("Quick access"),
                    QatButton { icon: "save", tip: tr("Save (⌘S)"), cmd: Cmd::Save }
                    QatButton { icon: "undo", tip: tr("Undo (⌘Z)"), cmd: Cmd::Undo }
                    QatButton { icon: "redo", tip: tr("Redo (⇧⌘Z)"), cmd: Cmd::Redo }
                    div { class: "tool-pop",
                        button {
                            r#type: "button",
                            class: "qat-button qat-more",
                            title: tr("Quick access options"),
                            "aria-label": tr("Quick access options"),
                            "aria-haspopup": "menu",
                            "aria-expanded": if more() { "true" } else { "false" },
                            onclick: move |_| more.toggle(),
                            Icon { name: "chevron-down", size: 12 }
                        }
                        if more() {
                            PopoverMenu { class: "popover", label: tr("Quick access options"), open: more,
                                MenuItem { icon: "play-here", label: tr("Preview from this slide"), hint: "⇧F5", onclick: move |_| run(Cmd::Preview, doc, ui) }
                                MenuItem { icon: "play", label: tr("Present from the beginning"), hint: "F5", onclick: move |_| run(Cmd::Present, doc, ui) }
                                MenuItem { icon: "library", label: tr("All courses"), onclick: move |_| { nav.push(Route::Library {}); } }
                            }
                        }
                    }
                }
            }
            div { class: "titlebar-centre",
                topbar::TitleField {}
                span { class: "titlebar-app", "– SCORMCraft" }
            }
            div { class: "titlebar-right",
                SaveText {}
                if crate::LOCAL {
                    Link { class: "titlebar-link", to: Route::Assets {}, title: tr("Your images, audio and video"), {tr("Assets")} }
                } else {
                    crate::UserMenu {}
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

#[component]
fn TabStrip() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let has_selection = !doc.selection.read().is_empty();
    let current = commands::effective_tab((ui.ribbon_tab)(), has_selection);
    let collapsed = (ui.ribbon_collapsed)();
    let tabs = commands::visible_tabs(has_selection);
    let mut mounted = use_signal(HashMap::<TabId, Rc<MountedData>>::new);
    rsx! {
        div { class: "office-tabs",
            button { r#type: "button", class: "office-file", onclick: move |_| { ui.backstage_page.set("info"); ui.backstage.set(true) }, {tr("File")} }
            div { class: "office-tablist", role: "tablist", "aria-label": tr("Ribbon"),
                for id in tabs.clone() {
                    button {
                        key: "{id:?}",
                        r#type: "button",
                        role: "tab",
                        id: "ribbon-tab-{id:?}",
                        class: if id == current { if id == TabId::Format { "office-tab on contextual" } else { "office-tab on" } } else if id == TabId::Format { "office-tab contextual" } else { "office-tab" },
                        "aria-selected": if id == current { "true" } else { "false" },
                        "aria-controls": "ribbon-panel",
                        tabindex: if id == current { "0" } else { "-1" },
                        onmounted: move |e| { mounted.write().insert(id, e.data()); },
                        onclick: move |_| { ui.ribbon_tab.set(id); ui.ribbon_collapsed.set(false) },
                        onkeydown: {
                            let tabs = tabs.clone();
                            move |e: KeyboardEvent| {
                                let key = e.key().to_string();
                                if let Some(next) = commands::tab_after(&tabs, id, &key) {
                                    e.prevent_default();
                                    e.stop_propagation();
                                    ui.ribbon_tab.set(next);
                                    if let Some(m) = mounted.read().get(&next).cloned() {
                                        spawn(async move { let _ = m.set_focus(true).await; });
                                    }
                                }
                            }
                        },
                        {tr(id.tab().label)}
                    }
                }
            }
            span { class: "studio-spacer" }
            button { r#type: "button", class: "office-icon", title: tr("Help"), "aria-label": tr("Help"), onclick: move |_| { ui.ribbon_tab.set(TabId::Help); ui.ribbon_collapsed.set(false) },
                Icon { name: "question", size: 16 }
            }
            button {
                r#type: "button",
                class: "office-icon",
                title: if collapsed { tr("Expand the ribbon") } else { tr("Collapse the ribbon") },
                "aria-label": if collapsed { tr("Expand the ribbon") } else { tr("Collapse the ribbon") },
                "aria-expanded": if collapsed { "false" } else { "true" },
                onclick: move |_| ui.ribbon_collapsed.toggle(),
                Icon { name: if collapsed { "chevron-down" } else { "arrow-up" }, size: 14 }
            }
        }
    }
}

#[component]
fn RibbonBody() -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    if (ui.ribbon_collapsed)() {
        return rsx! {};
    }
    let has_selection = !doc.selection.read().is_empty();
    let current = commands::effective_tab((ui.ribbon_tab)(), has_selection);
    // Keyed by the tab, so each tab measures its own groups.
    rsx! { RibbonPanel { key: "{current:?}", current } }
}

/// The open tab's groups. They fold into buttons, in order from the right,
/// when the window is too narrow for all of them, so the ribbon never scrolls.
#[component]
fn RibbonPanel(current: TabId) -> Element {
    let fit = gallery::use_fit();
    use_context_provider(|| fit);
    let mut avail = fit.avail;
    let tab = current.tab();
    rsx! {
        div {
            class: "ribbon-body",
            id: "ribbon-panel",
            role: "tabpanel",
            "aria-labelledby": "ribbon-tab-{current:?}",
            onresize: move |e: ResizeEvent| {
                if let Ok(size) = e.get_content_box_size() {
                    if (size.width - avail()).abs() > 0.5 {
                        avail.set(size.width);
                    }
                }
            },
            match tab.content {
                Content::Groups(groups) => rsx! {
                    for g in groups.iter() {
                        Group { key: "{current:?}-{g.name}", label: g.name,
                            for (i, item) in g.items.iter().enumerate() {
                                ItemView { key: "{i}", item: *item }
                            }
                        }
                    }
                },
                Content::Design => rsx! { design::DesignTab {} },
                Content::Transitions => rsx! { transitions::TransitionsTab {} },
                Content::Format => rsx! { format::FormatTab {} },
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[component]
fn ItemView(item: Item) -> Element {
    match item {
        Item::Big(b) => rsx! { BigButton { btn: b } },
        Item::BigSplit(b, menu) => rsx! { SplitButton { btn: b, menu } },
        Item::BigMenu { label, tip, icon, menu } => rsx! { MenuButton { label: tr(label), tip: tr(tip), icon, menu } },
        Item::Stack(bs) => rsx! {
            div { class: "ribbon-stack",
                for b in bs.iter() {
                    SmallButton { key: "{b.label}", btn: *b }
                }
            }
        },
        Item::Widget(w) => rsx! { WidgetView { widget: w } },
    }
}

#[component]
fn BigButton(btn: Btn) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let st = state(doc, ui);
    let pressed = btn.cmd.pressed(&st);
    let class = if pressed == Some(true) { "ribbon-big active" } else { "ribbon-big" };
    if let Cmd::Help(page) = btn.cmd {
        return rsx! {
            a { class: "{class}", href: page.url(), target: "_blank", rel: "noopener noreferrer", title: tr(btn.tip), "aria-label": tr(btn.tip),
                Icon { name: btn.icon, size: 32 }
                span { class: "ribbon-label", {tr(btn.label)} }
            }
        };
    }
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            title: tr(btn.tip),
            "aria-label": tr(btn.tip),
            "aria-pressed": pressed.map(|p| if p { "true" } else { "false" }),
            disabled: !btn.cmd.enabled(&st),
            onclick: move |_| run(btn.cmd, doc, ui),
            Icon { name: btn.icon, size: 32 }
            span { class: "ribbon-label", {tr(btn.label)} }
        }
    }
}

#[component]
fn SmallButton(btn: Btn) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let st = state(doc, ui);
    let pressed = btn.cmd.pressed(&st);
    let class = if pressed == Some(true) { "ribbon-small active" } else { "ribbon-small" };
    if let Cmd::Help(page) = btn.cmd {
        return rsx! {
            a { class: "{class}", href: page.url(), target: "_blank", rel: "noopener noreferrer", title: tr(btn.tip), "aria-label": tr(btn.tip),
                Icon { name: btn.icon }
                span { class: "ribbon-label", {tr(btn.label)} }
            }
        };
    }
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            title: tr(btn.tip),
            "aria-label": tr(btn.tip),
            "aria-pressed": pressed.map(|p| if p { "true" } else { "false" }),
            disabled: !btn.cmd.enabled(&st),
            onclick: move |_| run(btn.cmd, doc, ui),
            Icon { name: btn.icon }
            span { class: "ribbon-label", {tr(btn.label)} }
        }
    }
}

/// A large button whose whole face opens a menu.
#[component]
fn MenuButton(label: String, tip: String, icon: String, menu: Menu) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "tool-pop ribbon-pop",
            button {
                r#type: "button",
                class: if open() { "ribbon-big open" } else { "ribbon-big" },
                title: "{tip}",
                "aria-label": "{tip}",
                "aria-haspopup": "menu",
                "aria-expanded": if open() { "true" } else { "false" },
                onclick: move |_| open.toggle(),
                Icon { name: icon, size: 32 }
                span { class: "ribbon-label", "{label}" Icon { name: "chevron-down", size: 10 } }
            }
            if open() {
                PopoverMenu { class: "popover", label: tip.clone(), open, MenuBody { menu } }
            }
        }
    }
}

/// A large button whose upper half runs its command and lower half opens a menu.
#[component]
fn SplitButton(btn: Btn, menu: Menu) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "tool-pop ribbon-pop ribbon-splitbtn",
            button {
                r#type: "button",
                class: "ribbon-big split-top",
                title: tr(btn.tip),
                "aria-label": tr(btn.tip),
                onclick: move |_| run(btn.cmd, doc, ui),
                Icon { name: btn.icon, size: 32 }
            }
            button {
                r#type: "button",
                class: if open() { "ribbon-splitarrow open" } else { "ribbon-splitarrow" },
                title: trf!("{label}: choose a layout", label = tr(btn.label)),
                "aria-label": trf!("{label}: choose a layout", label = tr(btn.label)),
                "aria-haspopup": "menu",
                "aria-expanded": if open() { "true" } else { "false" },
                onclick: move |_| open.toggle(),
                span { class: "ribbon-label", {tr(btn.label)} Icon { name: "chevron-down", size: 10 } }
            }
            if open() {
                PopoverMenu { class: "popover wide", label: tr(btn.label), open, MenuBody { menu } }
            }
        }
    }
}

#[component]
fn MenuBody(menu: Menu) -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    // A course themed with a pack offers the pack's templates under New Slide.
    let packs = use_context::<crate::editor::themes::Packs>();
    let uses_pack = doc.course.read().theme.pack.is_some();
    let tenant = doc.tenant;
    use_effect(move || {
        if doc.course.read().theme.pack.is_some() {
            packs.ensure(tenant);
        }
    });
    rsx! {
        for (i, e) in menu.entries().into_iter().enumerate() {
            match e {
                Entry::Cmd { cmd, label, icon } => rsx! {
                    MenuItem { key: "{i}", icon, label: tr(label), onclick: move |_| run(cmd, doc, ui) }
                },
                Entry::Title(t) => rsx! { div { key: "{i}", class: "popover-title", {tr(t)} } },
                Entry::Rule => rsx! { hr { key: "{i}" } },
                Entry::Templates => rsx! {
                    if uses_pack { crate::editor::themes::TemplateMenu { key: "{i}" } }
                },
            }
        }
    }
}

#[component]
fn WidgetView(widget: Widget) -> Element {
    let doc = use_context::<Doc>();
    match widget {
        Widget::TextFormat => rsx! { div { class: "ribbon-text", home::TextTools {} } },
        Widget::ShapeColours => rsx! { home::ShapeTools {} },
        Widget::ArrangeTools => rsx! {
            div { class: "tool-cluster ribbon-arrange", role: "group", "aria-label": tr("Arrange"),
                home::ArrangeMenu {}
                crate::editor::canvas::AlignMenu {}
                crate::editor::canvas::FlipTools {}
            }
        },
        Widget::PicturePicker => rsx! {
            super::BigUpload { icon: "picture", label: tr("Picture"), tip: tr("Add a picture"), accept: "image/*", on_pick: move |e| insert::upload_and_insert(doc, e) }
        },
        Widget::MediaPicker => rsx! {
            super::BigUpload { icon: "video", label: tr("Video or Audio"), tip: tr("Add video or audio"), accept: "video/*,audio/*", on_pick: move |e| insert::upload_and_insert(doc, e) }
        },
        Widget::Components => rsx! { div { class: "ribbon-stack", insert::ComponentsMenu {} } },
        Widget::GridMenu => rsx! {
            div { class: "ribbon-stack",
                super::Popover { icon: "grid", title: tr("Guides and grid settings"), label: tr("Grid options"), crate::editor::canvas::GridMenuItems {} }
            }
        },
        Widget::Review => rsx! { div { class: "ribbon-stack", review::ReviewButton {} } },
        Widget::Updates => rsx! { div { class: "ribbon-stack", crate::DesktopUpdatesMenu {} } },
    }
}

// ---------------------------------------------------------------------------
// Open views
// ---------------------------------------------------------------------------

/// The strip under the ribbon: the views that are open (Story View, and the
/// slide being edited) and the device the slide is shown on.
#[component]
pub fn DocTabs() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let course = doc.course.read().clone();
    let current = doc.slide.read().clone();
    let position = course.slides().position(|s| s.id() == &current).map(|i| i + 1).unwrap_or(1);
    let name = doc.current_slide().map(|s| s.base.name.clone()).unwrap_or_default();
    let label = if name.trim().is_empty() { trf!("Slide {position}", position = position) } else { format!("{position}. {name}") };
    let story = (ui.story)();
    let phone = (ui.phone_view)();
    rsx! {
        div { class: "doctabs",
            div { class: "doctabs-list", role: "tablist", "aria-label": tr("Open views"),
                button { r#type: "button", role: "tab", class: if story { "doctab on" } else { "doctab" }, "aria-selected": if story { "true" } else { "false" }, onclick: move |_| ui.story.set(true), {tr("Story View")} }
                button { r#type: "button", role: "tab", class: if story { "doctab" } else { "doctab on" }, "aria-selected": if story { "false" } else { "true" }, onclick: move |_| ui.story.set(false), "{label}" }
            }
            span { class: "studio-spacer" }
            span { class: "doctabs-device", role: "group", "aria-label": tr("Show the slide on"),
                button { r#type: "button", class: if phone { "doctab-icon" } else { "doctab-icon on" }, "aria-pressed": if phone { "false" } else { "true" }, title: tr("Desktop"), "aria-label": tr("Desktop"), onclick: move |_| ui.phone_view.set(false),
                    Icon { name: "desktop", size: 16 }
                }
                button { r#type: "button", class: if phone { "doctab-icon on" } else { "doctab-icon" }, "aria-pressed": if phone { "true" } else { "false" }, title: tr("Phone, held upright"), "aria-label": tr("Phone"), onclick: move |_| ui.phone_view.set(true),
                    Icon { name: "phone", size: 16 }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The docked side panel
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DockTab {
    Slide,
    Animations,
    Review,
}

/// The right-hand panel, docked: a tab for the slide (Triggers and
/// Properties, in sections that fold) and tabs for the Animation and Review
/// panes while they are open.
#[component]
pub fn Dock() -> Element {
    let doc = use_context::<Doc>();
    let ui = use_context::<Ui>();
    let mut chosen = use_signal(|| DockTab::Slide);
    // Opening one of the other panes brings its tab forward.
    use_effect(move || {
        if (ui.animation_pane)() {
            chosen.set(DockTab::Animations);
        }
    });
    use_effect(move || {
        if (ui.review_pane)() {
            chosen.set(DockTab::Review);
        }
    });
    let mut tabs = vec![(DockTab::Slide, tr("Slide"))];
    if (ui.animation_pane)() {
        tabs.push((DockTab::Animations, tr("Animations")));
    }
    if (ui.review_pane)() {
        tabs.push((DockTab::Review, tr("Review")));
    }
    let active = if tabs.iter().any(|(t, _)| *t == chosen()) { chosen() } else { DockTab::Slide };
    let one_block = doc.selection.read().len() == 1;
    rsx! {
        div { class: "dock", role: "complementary", "aria-label": tr("Side panel"),
            div { class: "dock-tabs", role: "tablist", "aria-label": tr("Side panel"),
                for (t, label) in tabs.iter().copied() {
                    button {
                        key: "{label}",
                        r#type: "button",
                        role: "tab",
                        class: if t == active { "dock-tab on" } else { "dock-tab" },
                        "aria-selected": if t == active { "true" } else { "false" },
                        onclick: move |_| chosen.set(t),
                        "{label}"
                    }
                }
            }
            div { class: "dock-body",
                match active {
                    // On a question slide the question leads: it is in the properties.
                    DockTab::Slide if !one_block && doc.current_slide().is_some_and(|s| matches!(s.kind, SlideKind::Quiz { .. })) => rsx! {
                        DockSection { title: tr("Slide Properties"), open: ui.format_pane, inspector::Inspector {} }
                        DockSection { title: tr("Triggers"), open: ui.triggers_pane, triggers::TriggersPane {} }
                    },
                    DockTab::Slide => rsx! {
                        DockSection { title: tr("Triggers"), open: ui.triggers_pane, triggers::TriggersPane {} }
                        DockSection { title: if one_block { tr("Properties") } else { tr("Slide Properties") }, open: ui.format_pane, inspector::Inspector {} }
                    },
                    DockTab::Animations => rsx! { animation_pane::AnimationPane {} },
                    DockTab::Review => rsx! { review::ReviewPane {} },
                }
            }
        }
    }
}

/// A section of the dock with a grey header band that folds it.
#[component]
fn DockSection(title: String, open: Signal<bool>, children: Element) -> Element {
    let mut open = open;
    let on = open();
    rsx! {
        section { class: "dock-section",
            button {
                r#type: "button",
                class: "dock-band",
                "aria-expanded": if on { "true" } else { "false" },
                onclick: move |_| open.toggle(),
                Icon { name: "chevron-down", size: 12 }
                span { "{title}" }
            }
            if on {
                div { class: "dock-section-body", {children} }
            }
        }
    }
}
