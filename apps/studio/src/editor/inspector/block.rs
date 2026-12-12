//! The selected block's properties: arrangement, fill and border, then a
//! section for its kind.

use dioxus::prelude::*;
use scormcraft_core::schema::{VideoProvider, 
    Block, BlockKind, BlockLocalizedString, ButtonAction, ButtonActionType, FontWeight, ShapeKind, TextAlign,
    TextStyle,
};
use scormcraft_core::{Color, Id, MediaSrc};
use scormcraft_edit::{find_block, Op};

use super::super::{alpha, paint, stack, Doc};
use crate::i18n::{mark, tr};
use super::asset_picker::AssetPicker;
use super::fields::{set_text, Check, ColorField, NumberField, TextField};

/// Replace the block with `f` applied to its current version. `field` names
/// the property edited, by its course-JSON name; consecutive edits to the
/// same block and field merge into one undo step.
fn patch(doc: Doc, block: &Block, field: &str, f: impl FnOnce(&mut Block)) {
    // Copy the block out and let go of the course before editing: a live
    // reference would make the edit copy the whole document.
    let Some(current) = find_block(&doc.course.peek(), block.id()).cloned() else { return };
    let mut b = current.clone();
    f(&mut b);
    if b != current {
        doc.edit(Op::ReplaceBlock { block: b }, Some(&format!("{}:{field}", block.id())));
    }
}

/// An `on_change` handler that patches `block` with `set`.
pub(super) fn setter<T: 'static>(doc: Doc, block: &Block, field: &'static str, set: impl Fn(&mut Block, T) + 'static) -> impl FnMut(T) + 'static {
    let block = block.clone();
    move |v: T| patch(doc, &block, field, |x| set(x, v))
}

/// A select's options: the value, its `<option>` value and its label.
pub(super) type Options<T> = [(T, &'static str, &'static str)];

/// The value whose option is `v`, or the first one.
pub(super) fn chosen<T: Copy>(options: &Options<T>, v: &str) -> T {
    options.iter().find(|o| o.1 == v).unwrap_or(&options[0]).0
}

/// A block type's name as a person reads it ("scroll panel"), from its wire
/// name ("scroll-panel").
pub(crate) fn type_label(name: &str) -> String {
    match name {
        "text" => tr("text"),
        "image" => tr("image"),
        "video" => tr("video"),
        "audio" => tr("audio"),
        "shape" => tr("shape"),
        "button" => tr("button"),
        "hotspot" => tr("hotspot"),
        "embed" => tr("embed"),
        "slider" => tr("slider"),
        "dial" => tr("dial"),
        "marker" => tr("marker"),
        "scroll-panel" => tr("scroll panel"),
        "character" => tr("character"),
        "svg" => tr("svg"),
        "group" => tr("group"),
        "component-instance" => tr("component instance"),
        "container" => tr("container"),
        "template-instance" => tr("template instance"),
        other => other,
    }
    .to_owned()
}

#[component]
pub(super) fn BlockPanel(block: Block) -> Element {
    let doc = use_context::<Doc>();
    let locale = doc.course.read().metadata.language.to_string();
    rsx! {
        h2 { class: "studio-panel-title", {type_label(block.kind.type_name())} }
        ArrangeSection { block: block.clone() }
        super::flow::LayoutSection { block: block.clone() }
        super::flow::SizingSection { block: block.clone() }
        FillSection { block: block.clone() }
        KindPanel { block: block.clone(), locale }
        super::super::accessibility::BlockA11ySection { block: block.clone() }
        super::states::StatesSection { block: block.clone() }
    }
}

#[component]
fn ArrangeSection(block: Block) -> Element {
    let doc = use_context::<Doc>();
    let done = move |_| doc.seal();
    let b = &block.base;
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Arrange")} }
            div { class: "studio-grid",
                NumberField { label: "X", value: b.position.x, on_done: done,
                    on_change: setter(doc, &block, "position.x", |x, v: f64| x.base.position.x = v) }
                NumberField { label: "Y", value: b.position.y, on_done: done,
                    on_change: setter(doc, &block, "position.y", |x, v: f64| x.base.position.y = v) }
                NumberField { label: tr("Width"), value: b.size.width, on_done: done,
                    on_change: setter(doc, &block, "size.width", |x, v: f64| x.base.size.width = v.max(1.0)) }
                NumberField { label: tr("Height"), value: b.size.height, on_done: done,
                    on_change: setter(doc, &block, "size.height", |x, v: f64| x.base.size.height = v.max(1.0)) }
                NumberField { label: tr("Rotation"), value: b.rotation, on_done: done,
                    on_change: setter(doc, &block, "rotation", |x, v: f64| x.base.rotation = v.rem_euclid(360.0)) }
                NumberField { label: tr("Opacity %"), value: b.opacity * 100.0, on_done: done,
                    on_change: setter(doc, &block, "opacity", |x, v: f64| x.base.opacity = (v / 100.0).clamp(0.0, 1.0)) }
            }
            div { class: "studio-row",
                Check { label: tr("Visible"), value: b.visible, on_change: setter(doc, &block, "visible", |x, v: bool| x.base.visible = v) }
                Check { label: tr("Locked"), value: b.locked, on_change: setter(doc, &block, "locked", |x, v: bool| x.base.locked = v) }
            }
            LayerOrder { block: block.clone() }
            TextField {
                label: tr("Name"),
                value: b.name.clone().unwrap_or_default(),
                on_change: setter(doc, &block, "name", |x, v: String| x.base.name = (!v.trim().is_empty()).then(|| v.trim().to_owned())),
                on_done: done,
            }
        }
    }
}

/// Border width and radius bounds, as `scormcraft-core` validates them.
const MAX_BORDER_WIDTH: f64 = 100.0;

#[component]
fn FillSection(block: Block) -> Element {
    let doc = use_context::<Doc>();
    let done = move |_| doc.seal();
    let border = block.base.border.clone();
    let theme = doc.course.read().theme.colors.clone();
    let fill = paint::fill(&block);
    let line = paint::line(&block);
    let (fill_theme, line_theme) = (theme.clone(), theme.clone());
    let (old_fill, old_line) = (fill.clone(), line.clone());
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Fill and border")} }
            ColorField {
                label: tr("Fill"),
                value: Color::try_from(fill.as_str()).ok(),
                on_change: setter(doc, &block, "fill", |x, c: Option<Color>| paint::set_fill(x, c)),
                on_done: done,
            }
            div { class: "studio-row",
                button { r#type: "button", class: "studio-button small ghost", onclick: {
                    let mut set = setter(doc, &block, "fill", |x, _: ()| paint::set_fill(x, None));
                    move |_| { set(()); doc.seal(); }
                }, {tr("No fill")} }
                button { r#type: "button", class: "studio-button small ghost", onclick: {
                    let mut set = setter(doc, &block, "border.width", |x, _: ()| paint::set_line(x, None));
                    move |_| { set(()); doc.seal(); }
                }, {tr("No outline")} }
            }
            div { class: "studio-grid",
                NumberField { label: tr("Fill transparency %"), value: alpha::transparency(&fill, &theme), on_done: done,
                    on_change: setter(doc, &block, "fill", move |x, v: f64| if let Ok(c) = Color::try_from(alpha::with_transparency(&old_fill, v, &fill_theme)) { paint::set_fill(x, Some(c)) }) }
                if !line.is_empty() {
                    NumberField { label: tr("Border transparency %"), value: alpha::transparency(&line, &line_theme), on_done: done,
                        on_change: setter(doc, &block, "border.color", move |x, v: f64| if let Ok(c) = Color::try_from(alpha::with_transparency(&old_line, v, &theme)) { paint::set_line(x, Some(c)) }) }
                }
                NumberField { label: tr("Border"), value: border.as_ref().map(|x| x.width).unwrap_or(0.0), on_done: done,
                    on_change: setter(doc, &block, "border.width", |x, v: f64| x.base.border.get_or_insert_with(Default::default).width = v.clamp(0.0, MAX_BORDER_WIDTH)) }
                NumberField { label: tr("Radius"), value: border.as_ref().map(|x| x.radius).unwrap_or(0.0), on_done: done,
                    on_change: setter(doc, &block, "border.radius", |x, v: f64| paint::set_corners(x, v)) }
            }
            ColorField {
                label: tr("Border colour"),
                value: Color::try_from(paint::line(&block).as_str()).ok(),
                // Clearing the text keeps the current colour: a border always has one.
                on_change: setter(doc, &block, "border.color", |x, c: Option<Color>| if let Some(c) = c { paint::set_line(x, Some(c)) }),
                on_done: done,
            }
        }
    }
}

/// Stacking order within the block's parent.
#[component]
fn LayerOrder(block: Block) -> Element {
    let doc = use_context::<Doc>();
    let course = doc.course.read().clone();
    let Some((_, at, count)) = stack::place(&course, block.id()) else { return rsx! {} };
    let mv = move |to: usize| {
        let op = stack::restack(&doc.course.peek(), block.id(), to);
        if let Some(op) = op {
            doc.edit(op, None);
        }
    };
    let (back, fwd) = (mv.clone(), mv);
    rsx! {
        div { class: "studio-row",
            button { r#type: "button", class: "studio-button small ghost", disabled: at == 0, onclick: move |_| back(at - 1), {tr("Send back")} }
            button { r#type: "button", class: "studio-button small ghost", disabled: at + 1 >= count, onclick: move |_| fwd(at + 1), {tr("Bring forward")} }
        }
    }
}

/// The section for the block's kind. Kinds without one yet say so.
#[component]
fn KindPanel(block: Block, locale: String) -> Element {
    let doc = use_context::<Doc>();
    match &block.kind {
        BlockKind::Text { content, style } => text_section(doc, &block, &locale, content, style),
        BlockKind::Image { src, alt, .. } => image_section(doc, &block, &locale, src, alt),
        BlockKind::Video { src, provider, trim_start_ms, trim_end_ms, .. } => rsx! {
            {media_section(doc, &block, src)}
            // A YouTube or Vimeo player can't be told where to stop.
            if *provider == VideoProvider::SelfHosted {
                {trim_section(doc, &block, *trim_start_ms, *trim_end_ms)}
            }
        },
        BlockKind::Audio { src, .. } => media_section(doc, &block, src),
        BlockKind::Shape { shape, .. } => shape_section(doc, &block, *shape),
        BlockKind::Button { label, action, .. } => button_section(doc, &block, &locale, label, action.as_ref()),
        BlockKind::Embed { html } => embed_section(doc, &block, html),
        BlockKind::Marker { label, content, .. } => marker_section(doc, &block, &locale, label, content),
        BlockKind::Slider { min, max, step, variable_id, .. } | BlockKind::Dial { min, max, step, variable_id, .. } => {
            range_section(doc, &block, *min, *max, *step, variable_id.clone())
        }
        _ => rsx! { p { class: "studio-muted", {tr("More settings for this block type are coming.")} } },
    }
}

/// Where a video starts and stops, typed in seconds.
fn trim_section(doc: Doc, block: &Block, start: Option<u32>, end: Option<u32>) -> Element {
    let secs = |ms: Option<u32>| ms.map(|m| format!("{}", f64::from(m) / 1000.0)).unwrap_or_default();
    let set = |block: Block, first: bool| {
        move |e: FormEvent| {
            // An empty box means "no trim" at that end.
            let ms = e.value().trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0).map(|s| (s * 1000.0).round().min(f64::from(u32::MAX)) as u32);
            let key = if first { "video.trimStartMs" } else { "video.trimEndMs" };
            patch(doc, &block, key, |x| {
                if let BlockKind::Video { trim_start_ms, trim_end_ms, .. } = &mut x.kind {
                    let (mine, other) = if first { (trim_start_ms, trim_end_ms) } else { (trim_end_ms, trim_start_ms) };
                    *mine = ms;
                    // A stop before the start can't be saved; drop the other end.
                    if let (Some(a), Some(b)) = (*mine, *other) {
                        if (first && a >= b) || (!first && a <= b) {
                            *other = None;
                        }
                    }
                }
            });
            doc.seal();
        }
    };
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Trim")} }
            p { class: "studio-muted", {tr("Play only part of the video. The file isn't cut, so its progress bar still shows the full length.")} }
            label { class: "studio-field", span { {tr("Start at (seconds)")} }
                input { r#type: "number", min: "0", step: "0.1", value: "{secs(start)}", onchange: set(block.clone(), true), onkeydown: move |e| e.stop_propagation() }
            }
            label { class: "studio-field", span { {tr("Stop at (seconds)")} }
                input { r#type: "number", min: "0", step: "0.1", value: "{secs(end)}", onchange: set(block.clone(), false), onkeydown: move |e| e.stop_propagation() }
            }
        }
    }
}

fn text_style(x: &mut Block) -> Option<&mut TextStyle> {
    match &mut x.kind {
        BlockKind::Text { style, .. } => Some(style),
        _ => None,
    }
}

/// Font size bounds; `scormcraft-core` allows any positive size up to 1000.
const MIN_FONT_SIZE: f64 = 1.0;
const MAX_FONT_SIZE: f64 = 1000.0;

const TEXT_ALIGNS: &Options<TextAlign> = &[
    (TextAlign::Left, "left", mark("Left")),
    (TextAlign::Center, "center", mark("Centre")),
    (TextAlign::Right, "right", mark("Right")),
    (TextAlign::Justify, "justify", mark("Justify")),
];

/// The theme's styles of one kind, as (id, name), and the one in use.
#[component]
fn ThemeStylePicker(label: String, styles: Vec<(Id, String)>, current: Option<Id>, on_pick: EventHandler<Option<Id>>) -> Element {
    if styles.is_empty() {
        return rsx! {};
    }
    // A style id the theme no longer has reads as no style.
    let current = current.filter(|c| styles.iter().any(|(id, _)| id == c));
    rsx! {
        label { class: "studio-field wide",
            span { "{label}" }
            select {
                onchange: move |e: FormEvent| on_pick.call(Id::try_from(e.value()).ok()),
                option { value: "", selected: current.is_none(), {tr("None")} }
                for (id, name) in styles {
                    option { key: "{id}", value: "{id}", selected: current.as_ref() == Some(&id), "{name}" }
                }
            }
        }
    }
}

fn text_section(doc: Doc, block: &Block, locale: &str, content: &BlockLocalizedString, style: &TextStyle) -> Element {
    let done = move |_| doc.seal();
    let loc = locale.to_owned();
    let presets = doc.course.read().theme.text_styles.clone();
    let names: Vec<(Id, String)> = presets.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    let pick = setter(doc, block, "style.preset", move |x, id: Option<Id>| {
        let Some(s) = text_style(x) else { return };
        match id.and_then(|id| presets.iter().find(|p| p.id == id)) {
            Some(p) => scormcraft_theme_packs::pick_text_style(s, p),
            None => s.preset = None,
        }
    });
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Text")} }
            ThemeStylePicker { label: tr("Theme style"), styles: names, current: style.preset.clone(), on_pick: pick }
            TextField {
                label: tr("Content (HTML)"),
                value: content.get(locale).unwrap_or_default().to_owned(),
                multiline: true,
                on_change: setter(doc, block, "content", move |x, v: String| if let BlockKind::Text { content, .. } = &mut x.kind { set_text(content, &loc, v) }),
                on_done: done,
            }
            div { class: "studio-grid",
                NumberField {
                    label: tr("Size"),
                    value: style.font_size,
                    on_change: setter(doc, block, "style.fontSize", |x, v: f64| if let Some(s) = text_style(x) { s.font_size = v.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE) }),
                    on_done: done,
                }
                label { class: "studio-field",
                    span { {tr("Weight")} }
                    select {
                        onchange: setter(doc, block, "style.fontWeight", |x, e: FormEvent| {
                            let w = if e.value() == "700" { FontWeight::W700 } else { FontWeight::W400 };
                            if let Some(s) = text_style(x) { s.font_weight = w }
                        }),
                        option { value: "400", selected: style.font_weight != FontWeight::W700, {tr("Regular")} }
                        option { value: "700", selected: style.font_weight == FontWeight::W700, {tr("Bold")} }
                    }
                }
                label { class: "studio-field",
                    span { {tr("Align")} }
                    select {
                        onchange: setter(doc, block, "style.textAlign", |x, e: FormEvent| {
                            let a = chosen(TEXT_ALIGNS, &e.value());
                            if let Some(s) = text_style(x) { s.text_align = a }
                        }),
                        for (a, v, l) in TEXT_ALIGNS {
                            option { key: "{v}", value: *v, selected: *a == style.text_align, {tr(l)} }
                        }
                    }
                }
            }
            ColorField {
                label: tr("Text colour"),
                value: Some(style.color.clone()),
                on_change: setter(doc, block, "style.color", |x, c: Option<Color>| if let (Some(c), Some(s)) = (c, text_style(x)) { s.color = c }),
                on_done: done,
            }
        }
    }
}

fn image_section(doc: Doc, block: &Block, locale: &str, src: &MediaSrc, alt: &BlockLocalizedString) -> Element {
    let loc = locale.to_owned();
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Image")} }
            AssetPicker {
                value: src.to_string(),
                accept: "image/*",
                on_pick: setter(doc, block, "src", |x, p: MediaSrc| if let BlockKind::Image { src, .. } = &mut x.kind { *src = p }),
            }
            TextField {
                label: tr("Alt text"),
                value: alt.get(locale).unwrap_or_default().to_owned(),
                on_change: setter(doc, block, "alt", move |x, v: String| if let BlockKind::Image { alt, .. } = &mut x.kind { set_text(alt, &loc, v) }),
                on_done: move |_| doc.seal(),
            }
        }
    }
}

fn media_section(doc: Doc, block: &Block, src: &MediaSrc) -> Element {
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Media")} }
            AssetPicker {
                value: src.to_string(),
                accept: "video/*,audio/*",
                on_pick: setter(doc, block, "src", |x, p: MediaSrc| match &mut x.kind {
                    BlockKind::Video { src, .. } | BlockKind::Audio { src, .. } => *src = p,
                    _ => {}
                }),
            }
        }
    }
}

const SHAPES: &Options<ShapeKind> = &[
    (ShapeKind::Rectangle, "rectangle", mark("rectangle")),
    (ShapeKind::Circle, "circle", mark("circle")),
    (ShapeKind::Triangle, "triangle", mark("triangle")),
    (ShapeKind::RightTriangle, "right-triangle", mark("right triangle")),
    (ShapeKind::Line, "line", mark("line")),
    (ShapeKind::Arrow, "arrow", mark("arrow")),
    (ShapeKind::Star, "star", mark("star")),
];

fn shape_section(doc: Doc, block: &Block, shape: ShapeKind) -> Element {
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Shape")} }
            label { class: "studio-field",
                span { {tr("Kind")} }
                select {
                    onchange: setter(doc, block, "shape", |x, e: FormEvent| {
                        let k = chosen(SHAPES, &e.value());
                        if let BlockKind::Shape { shape, .. } = &mut x.kind { *shape = k }
                    }),
                    for (k, v, l) in SHAPES {
                        option { key: "{v}", value: *v, selected: *k == shape, {tr(l)} }
                    }
                }
            }
        }
    }
}

const BUTTON_ACTIONS: &Options<Option<ButtonActionType>> = &[
    (None, "", mark("Nothing (use triggers)")),
    (Some(ButtonActionType::NextSlide), "next", mark("Next slide")),
    (Some(ButtonActionType::PrevSlide), "prev", mark("Previous slide")),
    (Some(ButtonActionType::GoToSlide), "slide", mark("Go to slide…")),
    (Some(ButtonActionType::OpenUrl), "url", mark("Open web page…")),
    (Some(ButtonActionType::Submit), "submit", mark("Submit")),
];

fn set_action_target(x: &mut Block, target: String) {
    if let BlockKind::Button { action: Some(a), .. } = &mut x.kind {
        a.target = Some(target)
    }
}

fn embed_section(doc: Doc, block: &Block, html: &str) -> Element {
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Embed")} }
            TextField {
                label: tr("Embed code (HTML)"),
                value: html.to_owned(),
                multiline: true,
                on_change: setter(doc, block, "html", |x, v: String| if let BlockKind::Embed { html } = &mut x.kind { *html = v }),
                on_done: move |_| doc.seal(),
            }
            p { class: "studio-muted", {tr("Scripts run only in the published course, in a sandbox, not in the studio.")} }
        }
    }
}

fn marker_section(doc: Doc, block: &Block, locale: &str, label: &BlockLocalizedString, content: &BlockLocalizedString) -> Element {
    let (l1, l2) = (locale.to_owned(), locale.to_owned());
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Info marker")} }
            TextField {
                label: tr("Title"),
                value: label.get(locale).unwrap_or_default().to_owned(),
                on_change: setter(doc, block, "label", move |x, v: String| if let BlockKind::Marker { label, .. } = &mut x.kind { set_text(label, &l1, v) }),
                on_done: move |_| doc.seal(),
            }
            TextField {
                label: tr("Pop-up text (HTML)"),
                value: content.get(locale).unwrap_or_default().to_owned(),
                multiline: true,
                on_change: setter(doc, block, "content", move |x, v: String| if let BlockKind::Marker { content, .. } = &mut x.kind { set_text(content, &l2, v) }),
                on_done: move |_| doc.seal(),
            }
        }
    }
}

/// A slider's or dial's range and the variable it sets.
fn range_section(doc: Doc, block: &Block, min: f64, max: f64, step: f64, variable: Option<Id>) -> Element {
    let numbers: Vec<(Id, String)> = doc
        .course
        .read()
        .variables
        .iter()
        .filter(|v| matches!(v.default_value, scormcraft_core::schema::ScalarValue::Number(_)))
        .map(|v| (v.id.clone(), v.name.clone()))
        .collect();
    fn range(x: &mut Block) -> Option<(&mut f64, &mut f64, &mut f64, &mut Option<Id>)> {
        match &mut x.kind {
            BlockKind::Slider { min, max, step, variable_id, .. } | BlockKind::Dial { min, max, step, variable_id, .. } => {
                Some((min, max, step, variable_id))
            }
            _ => None,
        }
    }
    let done = move |_| doc.seal();
    rsx! {
        section { class: "studio-section",
            h3 { if matches!(block.kind, BlockKind::Dial { .. }) { {tr("Dial")} } else { {tr("Slider")} } }
            div { class: "studio-grid",
                NumberField { label: tr("From"), value: min, on_change: setter(doc, block, "min", |x, v: f64| if let Some(r) = range(x) { *r.0 = v }), on_done: done }
                NumberField { label: tr("To"), value: max, on_change: setter(doc, block, "max", |x, v: f64| if let Some(r) = range(x) { *r.1 = v }), on_done: done }
                NumberField { label: tr("Step"), value: step, on_change: setter(doc, block, "step", |x, v: f64| if let Some(r) = range(x) { *r.2 = v.max(0.001) }), on_done: done }
            }
            label { class: "studio-field wide",
                span { {tr("Sets the variable")} }
                select {
                    onchange: setter(doc, block, "variableId", |x, e: FormEvent| if let Some(r) = range(x) { *r.3 = Id::try_from(e.value()).ok() }),
                    option { value: "", selected: variable.is_none(), {tr("None")} }
                    for (id, name) in numbers {
                        option { key: "{id}", value: "{id}", selected: variable.as_ref() == Some(&id), "{name}" }
                    }
                }
            }
            p { class: "studio-muted", {tr("Make number variables with Variables… in the ⋯ menu, or the Triggers pane.")} }
        }
    }
}

fn button_section(doc: Doc, block: &Block, locale: &str, label: &BlockLocalizedString, action: Option<&ButtonAction>) -> Element {
    let slides: Vec<(Id, String)> = doc.course.read().slides().map(|s| (s.id().clone(), s.base.name.clone())).collect();
    let presets = doc.course.read().theme.button_styles.clone();
    let names: Vec<(Id, String)> = presets.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    let current = match &block.kind {
        BlockKind::Button { style, .. } => style.as_ref().and_then(|s| s.preset.clone()),
        _ => None,
    };
    let pick = setter(doc, block, "style.preset", move |x, id: Option<Id>| match id.and_then(|id| presets.iter().find(|p| p.id == id)) {
        Some(p) => scormcraft_theme_packs::pick_button_style(x, p),
        None => {
            if let BlockKind::Button { style: Some(s), .. } = &mut x.kind {
                s.preset = None;
            }
        }
    });
    let kind = action.map(|a| a.kind);
    let target = action.and_then(|a| a.target.clone()).unwrap_or_default();
    let loc = locale.to_owned();
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Button")} }
            ThemeStylePicker { label: tr("Theme style"), styles: names, current, on_pick: pick }
            TextField {
                label: tr("Label"),
                value: label.get(locale).unwrap_or_default().to_owned(),
                on_change: setter(doc, block, "label", move |x, v: String| if let BlockKind::Button { label, .. } = &mut x.kind { set_text(label, &loc, v) }),
                on_done: move |_| doc.seal(),
            }
            label { class: "studio-field wide",
                span { {tr("When clicked")} }
                select {
                    // A new action starts without a target.
                    onchange: setter(doc, block, "action", |x, e: FormEvent| {
                        let a = chosen(BUTTON_ACTIONS, &e.value());
                        if let BlockKind::Button { action, .. } = &mut x.kind { *action = a.map(|kind| ButtonAction { kind, target: None }) }
                    }),
                    for (k, v, l) in BUTTON_ACTIONS {
                        option { key: "{v}", value: *v, selected: *k == kind, {tr(l)} }
                    }
                }
            }
            if kind == Some(ButtonActionType::GoToSlide) {
                label { class: "studio-field wide",
                    span { {tr("Slide")} }
                    select {
                        onchange: setter(doc, block, "action.target", |x, e: FormEvent| set_action_target(x, e.value())),
                        option { value: "", {tr("Choose…")} }
                        for (id, name) in slides {
                            option { key: "{id}", value: "{id}", selected: id.as_str() == target, "{name}" }
                        }
                    }
                }
            }
            if kind == Some(ButtonActionType::OpenUrl) {
                TextField {
                    label: tr("Web address (https://)"),
                    value: target,
                    on_change: setter(doc, block, "action.target", set_action_target),
                    on_done: move |_| doc.seal(),
                }
            }
        }
    }
}
