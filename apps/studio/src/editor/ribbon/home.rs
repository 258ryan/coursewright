//! Everyday tools for the toolbar: new slides by layout, text formatting,
//! fill and outline, and arrange; plus the shape list Insert shares.

use dioxus::prelude::*;
use scormcraft_core::schema::{FontStyle, FontWeight, ShapeKind, TextAlign, TextDecoration};
use scormcraft_core::Color;
use scormcraft_render::css::THEME_FONTS;

use super::{Big, ColorPick, Group, MenuItem, NumberBox, Popover, Small, Stack, Tool};
use crate::editor::actions::{self, Arrange, Layout};
use crate::editor::{alpha, paint};
use crate::editor::themes::{Packs, TemplateMenu};
use crate::editor::Doc;
use crate::i18n::{mark, tr};
use crate::trf;

/// Fonts offered in the font box: widely installed system faces.
pub const FONTS: [&str; 10] = [
    "Inter", "Arial", "Calibri", "Segoe UI", "Verdana", "Tahoma", "Georgia", "Times New Roman", "Trebuchet MS", "Courier New",
];

/// The font box's last entry, which opens the Google Fonts picker.
const MORE_FONTS: &str = "google-fonts";

/// Point sizes offered in the size box.
pub const SIZES: [u32; 16] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 32, 36, 48, 60, 72];

/// New slide, with the layouts under the arrow.
#[component]
pub fn NewSlideButton() -> Element {
    let doc = use_context::<Doc>();
    let packs = use_context::<Packs>();
    // A course themed with a pack offers the pack's templates here.
    let uses_pack = doc.course.read().theme.pack.is_some();
    let tenant = doc.tenant;
    use_effect(move || {
        if doc.course.read().theme.pack.is_some() {
            packs.ensure(tenant);
        }
    });
    rsx! {
        div { class: "tool-split",
            Tool { icon: "add", label: tr("Slide"), title: tr("New slide (Title and Content)"), onclick: move |_| actions::new_slide(doc, Layout::TitleAndContent) }
            Popover { icon: "slide", title: tr("New slide from a layout or template"), wide: uses_pack,
                div { class: "popover-title", {tr("Layouts")} }
                for layout in Layout::ALL {
                    MenuItem { key: "{layout.label()}", icon: layout.icon(), label: tr(layout.label()), onclick: move |_| actions::new_slide(doc, layout) }
                }
                TemplateMenu {}
            }
        }
    }
}

#[component]
pub fn TextTools() -> Element {
    let doc = use_context::<Doc>();
    let style = actions::selected_text_style(doc);
    let off = style.is_none();
    let style = style.unwrap_or_default();
    let bold = style.font_weight >= FontWeight::W600;
    let italic = style.font_style == FontStyle::Italic;
    let underline = style.text_decoration == TextDecoration::Underline;
    let size = style.font_size.round() as u32;
    let set = move |field: &'static str, f: fn(&mut scormcraft_core::schema::TextStyle)| {
        actions::patch_selected_once(doc, field, move |b| if let Some(s) = actions::text_style_mut(b) { f(s) })
    };
    let fonts = doc.course.read().theme.fonts.clone();
    let mut ui = use_context::<crate::editor::ui::Ui>();
    // Fonts the course carries: imported or added from Google.
    let course_fonts: Vec<String> = doc.course.read().fonts.values().map(|f| f.family.clone())
        .filter(|f| !FONTS.contains(&f.as_str())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let listed = course_fonts.contains(&style.font_family);
    let theme_fonts = [
        (THEME_FONTS[0], trf!("Theme heading ({font})", font = fonts.heading)),
        (THEME_FONTS[1], trf!("Theme body ({font})", font = fonts.body)),
    ];
    let align = move |a: TextAlign| actions::patch_selected_once(doc, "style.textAlign", move |b| if let Some(s) = actions::text_style_mut(b) { s.text_align = a });
    rsx! {
        div { class: "tool-cluster", role: "group", "aria-label": tr("Text"),
                    select {
                        class: "tool-select font",
                        "aria-label": tr("Font"),
                        disabled: off,
                        onchange: move |e: FormEvent| {
                            let family = e.value();
                            if family == MORE_FONTS {
                                ui.google_fonts.set(true);
                                return;
                            }
                            actions::patch_selected_once(doc, "style.fontFamily", move |b| if let Some(s) = actions::text_style_mut(b) { s.font_family = family.clone() })
                        },
                        // The theme's fonts, which the text follows when the theme changes.
                        for (var, name) in theme_fonts.iter() {
                            option { key: "{var}", value: "{var}", selected: style.font_family == *var, "{name}" }
                        }
                        if !listed && !FONTS.contains(&style.font_family.as_str()) && !THEME_FONTS.contains(&style.font_family.as_str()) {
                            option { value: "{style.font_family}", selected: true, "{style.font_family}" }
                        }
                        for f in course_fonts.iter() {
                            option { key: "{f}", value: "{f}", selected: style.font_family == *f, style: "font-family:'{f}'", "{f}" }
                        }
                        for f in FONTS {
                            option { key: "{f}", value: f, selected: style.font_family == f, style: "font-family:'{f}'", "{f}" }
                        }
                        if crate::editor::google_fonts::AVAILABLE {
                            option { value: MORE_FONTS, {tr("More from Google Fonts…")} }
                        }
                    }
                    select {
                        class: "tool-select size",
                        "aria-label": tr("Font size"),
                        disabled: off,
                        onchange: move |e: FormEvent| if let Ok(n) = e.value().parse::<f64>() {
                            actions::patch_selected_once(doc, "style.fontSize", move |b| if let Some(s) = actions::text_style_mut(b) { s.font_size = n })
                        },
                        if !SIZES.contains(&size) {
                            option { value: "{size}", selected: true, "{size}" }
                        }
                        for n in SIZES {
                            option { key: "{n}", value: "{n}", selected: n == size, "{n}" }
                        }
                    }
                    Small { icon: "bold", title: tr("Bold"), active: bold, disabled: off, onclick: move |_| {
                        if bold { set("style.fontWeight", |s| s.font_weight = FontWeight::W400) } else { set("style.fontWeight", |s| s.font_weight = FontWeight::W700) }
                    } }
                    Small { icon: "italic", title: tr("Italic"), active: italic, disabled: off, onclick: move |_| {
                        if italic { set("style.fontStyle", |s| s.font_style = FontStyle::Normal) } else { set("style.fontStyle", |s| s.font_style = FontStyle::Italic) }
                    } }
                    Small { icon: "underline", title: tr("Underline"), active: underline, disabled: off, onclick: move |_| {
                        if underline { set("style.textDecoration", |s| s.text_decoration = TextDecoration::None) } else { set("style.textDecoration", |s| s.text_decoration = TextDecoration::Underline) }
                    } }
                    ColorPick {
                        icon: "font-color",
                        label: tr("Font colour"),
                        value: style.color.to_string(),
                        disabled: off,
                        on_pick: move |hex: String| if let Ok(c) = Color::try_from(hex) {
                            actions::patch_selected(doc, "style.color", move |b| if let Some(s) = actions::text_style_mut(b) { s.color = c.clone() })
                        },
                    }
                    Popover { icon: align_icon(style.text_align), title: tr("Alignment"), disabled: off,
                        MenuItem { icon: "align-left", label: tr("Left"), onclick: move |_| align(TextAlign::Left) }
                        MenuItem { icon: "align-center", label: tr("Centre"), onclick: move |_| align(TextAlign::Center) }
                        MenuItem { icon: "align-right", label: tr("Right"), onclick: move |_| align(TextAlign::Right) }
                        MenuItem { icon: "align-justify", label: tr("Justify"), onclick: move |_| align(TextAlign::Justify) }
                    }
                    Small { icon: "shrink-font", title: tr("Smaller"), disabled: off, onclick: move |_| set("style.fontSize", |s| s.font_size = grow(s.font_size, false)) }
                    Small { icon: "grow-font", title: tr("Bigger"), disabled: off, onclick: move |_| set("style.fontSize", |s| s.font_size = grow(s.font_size, true)) }
        }
    }
}

fn align_icon(a: TextAlign) -> &'static str {
    match a {
        TextAlign::Center => "align-center",
        TextAlign::Right => "align-right",
        TextAlign::Justify => "align-justify",
        _ => "align-left",
    }
}

/// The next size up or down in the size list.
fn grow(size: f64, up: bool) -> f64 {
    let now = size.round() as u32;
    let next = if up {
        SIZES.iter().copied().find(|&s| s > now).unwrap_or(now + 12)
    } else {
        SIZES.iter().rev().copied().find(|&s| s < now).unwrap_or(SIZES[0])
    };
    next as f64
}

/// Shapes offered by Insert.
pub const SHAPES: [(ShapeKind, &str, &str); 7] = [
    (ShapeKind::Rectangle, "rectangle", mark("Rectangle")),
    (ShapeKind::Circle, "circle", mark("Oval")),
    (ShapeKind::Triangle, "triangle", mark("Triangle")),
    (ShapeKind::RightTriangle, "right-triangle", mark("Right triangle")),
    (ShapeKind::Line, "line", mark("Line")),
    (ShapeKind::Arrow, "arrow", mark("Arrow")),
    (ShapeKind::Star, "star", mark("Star")),
];

/// Fill and outline colour of the selection.
#[component]
pub fn ShapeTools() -> Element {
    let doc = use_context::<Doc>();
    let blocks = actions::selected_blocks(doc);
    let first = blocks.first();
    let fill = first.map(paint::fill).unwrap_or_default();
    let line = first.map(paint::line).unwrap_or_default();
    let theme = doc.course.read().theme.colors.clone();
    let see_through = alpha::transparency(&fill, &theme);
    let old_fill = fill.clone();
    let rounds = first.is_some_and(paint::has_corners);
    let corners = first.and_then(|b| b.base.border.as_ref()).map_or(0.0, |x| x.radius);
    rsx! {
        div { class: "tool-cluster", role: "group", "aria-label": tr("Colour"),
            ColorPick { icon: "fill", label: tr("Fill colour"), value: fill.clone(),
                on_pick: move |hex: String| if let Ok(c) = Color::try_from(hex) { actions::patch_selected(doc, "fill", move |b| paint::set_fill(b, Some(c.clone()))) } }
            ColorPick { icon: "border", label: tr("Outline colour"), value: line,
                on_pick: move |hex: String| if let Ok(c) = Color::try_from(hex) { actions::patch_selected(doc, "border.color", move |b| paint::set_line(b, Some(c.clone()))) } }
            if first.is_some() {
                NumberBox { label: tr("Fill transparency"), unit: "%", value: see_through,
                    on_change: move |v: f64| if let Ok(c) = Color::try_from(alpha::with_transparency(&old_fill, v, &theme)) { actions::patch_selected(doc, "fill", move |b| paint::set_fill(b, Some(c.clone()))) } }
                if rounds {
                    NumberBox { label: tr("Corners"), unit: "px", value: corners,
                        on_change: move |v: f64| actions::patch_selected(doc, "border.radius", move |b| paint::set_corners(b, v)) }
                }
                button { r#type: "button", class: "studio-button small ghost", onclick: move |_| actions::patch_selected_once(doc, "fill", |b| paint::set_fill(b, None)), {tr("No fill")} }
                button { r#type: "button", class: "studio-button small ghost", onclick: move |_| actions::patch_selected_once(doc, "border.width", |b| paint::set_line(b, None)), {tr("No outline")} }
            }
        }
    }
}

/// Stacking order for one selected block, as a menu.
#[component]
pub fn ArrangeMenu() -> Element {
    let doc = use_context::<Doc>();
    let selection = doc.selection.read().clone();
    let one = selection.len() == 1;
    let (can_group, can_ungroup, can_component, can_detach) = {
        let course = doc.course.read();
        (
            crate::editor::group::group_op(&course, &selection).is_some(),
            crate::editor::group::selected_group(&course, &selection).is_some(),
            crate::editor::components::make_op(&course, &selection).is_some(),
            selection.len() == 1 && crate::editor::components::detach_op(&course, &selection[0]).is_some(),
        )
    };
    rsx! {
        Popover { icon: "arrange", title: tr("Arrange"), disabled: selection.is_empty(),
            MenuItem { icon: "front", label: tr("Bring to front"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Front) }
            MenuItem { icon: "front", label: tr("Bring forward"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Forward) }
            MenuItem { icon: "back", label: tr("Send backward"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Backward) }
            MenuItem { icon: "back", label: tr("Send to back"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Back) }
            hr {}
            MenuItem { icon: "select", label: tr("Group"), hint: "⌘G", disabled: !can_group, onclick: move |_| actions::group_selected(doc) }
            MenuItem { icon: "select", label: tr("Ungroup"), hint: "⇧⌘G", disabled: !can_ungroup, onclick: move |_| actions::ungroup_selected(doc) }
            hr {}
            MenuItem { icon: "duplicate", label: tr("Make a component"), disabled: !can_component, onclick: move |_| actions::make_component(doc) }
            MenuItem { icon: "duplicate", label: tr("Detach from component"), disabled: !can_detach, onclick: move |_| actions::detach_component(doc) }
        }
    }
}

#[component]
pub fn ArrangeGroup() -> Element {
    let doc = use_context::<Doc>();
    let one = doc.selection.read().len() == 1;
    rsx! {
        Group { label: mark("Arrange"),
            Big { icon: "front", label: tr("Bring to Front"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Front) }
            Big { icon: "back", label: tr("Send to Back"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Back) }
            Stack {
                Small { icon: "front", label: tr("Bring Forward"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Forward) }
                Small { icon: "back", label: tr("Send Backward"), disabled: !one, onclick: move |_| actions::arrange(doc, Arrange::Backward) }
            }
        }
    }
}
