//! What goes inside a block's box, one function per block kind.
//!
//! [`BlockContent`] only dispatches. The per-kind functions are plain
//! functions, not components: they call no hooks, so they add no component
//! boundary and can be read as templates. Kinds that need state of their own
//! (the marker's popover, the slider's value) render a small component.

use std::collections::BTreeMap;
use std::sync::Arc;

use dioxus::prelude::*;
use scormcraft_core::schema::{
    Block, BlockKind, BlockLocalizedString, Component, HotspotShape, ImageBlockFit, ImageCrop, ImageFilter,
    ScalarValue, ScrollDirection, ShapeKind, SlotFill, TextStyle, VideoChapter, VideoProvider,
};
use scormcraft_core::schema::expand::Expansion;
use scormcraft_core::{CaptionSrc, Id, LocaleKey, MediaSrc, SafeKey};

use super::video::{AudioPlayer, VideoPlayer};
use super::{BlockEvent, BlockView, Env};
use crate::css;
use crate::flow::FlowParent;
use crate::html;

#[component]
pub(super) fn BlockContent(
    block: Block,
    t_ms: f64,
    /// How much of a text block is typed so far, while Typewriter plays.
    #[props(default)]
    typed: Option<f64>,
) -> Element {
    let env = use_context::<Env>();
    let id = block.id().clone();
    match &block.kind {
        BlockKind::Text { content, style } => text(&env, content, style, typed),
        BlockKind::Image { src, alt, fit, filter, crop } => image(&env, src, alt, *fit, filter.as_ref(), crop.as_ref()),
        BlockKind::Video { src, provider, autoplay, captions, chapters, trim_start_ms, trim_end_ms } => {
            video(env, &block, src, *provider, *autoplay, captions, chapters, (*trim_start_ms, *trim_end_ms))
        }
        BlockKind::Audio { src, autoplay, show_on_canvas, captions, .. } => {
            audio(env, &block, src, *autoplay, show_on_canvas.unwrap_or(false), captions)
        }
        BlockKind::Shape { shape, .. } => shape_content(*shape),
        BlockKind::Button { label, style, .. } => button(&env, label, style.as_ref()),
        BlockKind::Hotspot { shape, feedback, .. } => hotspot(&env, &block, *shape, feedback.as_ref()),
        BlockKind::Embed { html } => embed(html),
        BlockKind::Slider { min, max, step, default_value, variable_id, label, show_value, fill_color, .. } => rsx! {
            RangeControl {
                min: *min, max: *max, step: *step, initial: *default_value, variable: variable_id.clone(),
                label: plain_label(&env, label.as_ref()), show_value: *show_value, accent: fill_color.to_string(),
            }
        },
        BlockKind::Dial { min, max, step, default_value, variable_id, label, fill_color, .. } => rsx! {
            RangeControl {
                min: *min, max: *max, step: *step, initial: *default_value, variable: variable_id.clone(),
                label: plain_label(&env, label.as_ref()), show_value: true, accent: fill_color.to_string(),
            }
        },
        BlockKind::Marker { label, content, color, .. } => rsx! {
            MarkerView { uid: id.to_string(), title: html::plain(&env.text(label)), body: html::sanitize(&env.text(content)), color: color.as_ref().map(|c| c.to_string()) }
        },
        BlockKind::ScrollPanel { inner_blocks, scroll_direction, show_scrollbar } => {
            scroll_panel(inner_blocks, *scroll_direction, *show_scrollbar, t_ms)
        }
        BlockKind::Svg { src, markup } => svg(&env, src, markup.as_deref()),
        BlockKind::Group { children } => rsx! { Children { blocks: children.clone(), t_ms } },
        BlockKind::Container { children, .. } => {
            let flow_parent = FlowParent::of(&block.kind).map(|p| p.reflowed(super::reflowing()));
            rsx! { Children { blocks: children.clone(), t_ms, flow_parent } }
        }
        BlockKind::ComponentInstance { component_id } => {
            let course = env.course();
            let allowed = match try_consume_context::<Memo<Arc<Expansion>>>() {
                Some(sizes) => sizes.read().problem(component_id).is_none(),
                None => Expansion::of(&course).problem(component_id).is_none(),
            };
            match course.components.iter().find(|c| &c.id == component_id) {
                Some(master) if allowed => component_instance(&block, master, t_ms),
                _ => rsx! {},
            }
        }
        BlockKind::Character { .. } => rsx! {},
        BlockKind::TemplateInstance { slots, .. } => template_instance(slots, t_ms),
    }
}

fn plain_label(env: &Env, label: Option<&BlockLocalizedString>) -> String {
    label.map(|l| html::plain(&env.text(l))).unwrap_or_default()
}

fn text(env: &Env, content: &BlockLocalizedString, style: &TextStyle, typed: Option<f64>) -> Element {
    let html = html::sanitize(&env.text(content));
    let html = if env.editing { html } else { html::with_values(&html, &env.view.read().values) };
    let html = match typed {
        Some(p) => html::typed(&html, p),
        None => html,
    };
    rsx! { div { style: "{css::text(style)}", dangerous_inner_html: "{html}" } }
}

fn image(env: &Env, src: &MediaSrc, alt: &BlockLocalizedString, fit: ImageBlockFit, filter: Option<&ImageFilter>, crop: Option<&ImageCrop>) -> Element {
    let fit = match fit {
        ImageBlockFit::Cover => "cover",
        ImageBlockFit::Contain => "contain",
        ImageBlockFit::Fill => "fill",
        ImageBlockFit::None => "none",
    };
    let f = filter.map(css::filter).unwrap_or_default();
    let blend = filter.and_then(|f| f.blend_mode).map(css::blend).unwrap_or("normal");
    if let Some(c) = crop {
        // The box shows part of the picture: the picture is laid out at the size
        // that part fills the box, and shifted so that part is in view.
        let (w, h) = (100.0 / c.width, 100.0 / c.height);
        let (x, y) = (-c.x / c.width * 100.0, -c.y / c.height * 100.0);
        return rsx! {
            div { style: "width:100%;height:100%;overflow:hidden;position:relative;filter:{f};mix-blend-mode:{blend};",
                img {
                    src: "{env.url(src)}",
                    alt: "{html::plain(&env.text(alt))}",
                    draggable: "false",
                    style: "position:absolute;left:{x}%;top:{y}%;width:{w}%;height:{h}%;max-width:none;object-fit:fill;display:block;",
                }
            }
        };
    }
    rsx! {
        img {
            src: "{env.url(src)}",
            alt: "{html::plain(&env.text(alt))}",
            draggable: "false",
            style: "width:100%;height:100%;object-fit:{fit};filter:{f};mix-blend-mode:{blend};display:block;",
        }
    }
}

/// From this block width (stage pixels) the chapter panel sits beside the video.
const WIDE_VIDEO: f64 = 720.0;

/// A provider link plays in the provider's iframe; anything else is a
/// `<video>` with caption tracks that reports when it ends.
#[allow(clippy::too_many_arguments)]
fn video(
    env: Env,
    block: &Block,
    src: &MediaSrc,
    provider: VideoProvider,
    autoplay: bool,
    captions: &Option<BTreeMap<LocaleKey, CaptionSrc>>,
    chapters: &[VideoChapter], trim: (Option<u32>, Option<u32>)) -> Element {
    let id = block.id().clone();
    let width = block.base.size.width;
    if let Some(url) = embed_url(provider, src.as_str()) {
        return rsx! {
            iframe {
                src: "{url}",
                title: "Video",
                style: "width:100%;height:100%;border:0;",
                allow: "fullscreen; picture-in-picture",
                "sandbox": "allow-scripts allow-same-origin allow-presentation",
                referrerpolicy: "strict-origin-when-cross-origin",
            }
        };
    }
    let base = env.assets.0.trim_end_matches('/').to_owned();
    // Chapters and a transcript need the player's own panel, and trimming its
    // handling of the media.
    if trim != (None, None) || !chapters.is_empty() || captions.as_ref().is_some_and(|c| !c.is_empty()) {
        let tracks = captions.iter().flatten().map(|(lang, track)| (lang.to_string(), format!("{base}/{track}"))).collect();
        return rsx! {
            VideoPlayer { start: f64::from(trim.0.unwrap_or(0)) / 1000.0, end: trim.1.map(|ms| f64::from(ms) / 1000.0),  block: id, src: env.url(src), autoplay: autoplay && !env.editing, tracks, chapters: chapters.to_vec(), wide: width >= WIDE_VIDEO }
        };
    }
    rsx! {
        video {
            src: "{env.url(src)}",
            controls: true,
            autoplay: autoplay && !env.editing,
            playsinline: true,
            // The arrow keys seek in the player; they are not slide navigation.
            onkeydown: move |e| e.stop_propagation(),
            style: "width:100%;height:100%;background:#000;",
            onended: move |_| env.emit.call(BlockEvent::MediaEnded(id.clone())),
            for (lang, track) in captions.iter().flatten() {
                track { key: "{lang}", kind: "captions", srclang: "{lang}", src: "{base}/{track}" }
            }
        }
    }
}

/// Audio is hidden unless the author put its controls on the canvas, where
/// it is a player with its own controls and its transcript.
fn audio(env: Env, block: &Block, src: &MediaSrc, autoplay: bool, visible: bool, captions: &Option<BTreeMap<LocaleKey, CaptionSrc>>) -> Element {
    let id = block.id().clone();
    if visible {
        let base = env.assets.0.trim_end_matches('/').to_owned();
        let tracks = captions.iter().flatten().map(|(lang, track)| (lang.to_string(), format!("{base}/{track}"))).collect();
        return rsx! {
            AudioPlayer { block: id, src: env.url(src), autoplay: autoplay && !env.editing, tracks, wide: block.base.size.width >= WIDE_VIDEO }
        };
    }
    rsx! {
        audio {
            src: "{env.url(src)}",
            onkeydown: move |e| e.stop_propagation(),
            autoplay: autoplay && !env.editing,
            style: "display:none;",
            onended: move |_| env.emit.call(BlockEvent::MediaEnded(id.clone())),
        }
    }
}

/// A shape is its box: `css::block_box` paints it and gives it the shape's
/// outline, so there is nothing to draw inside.
fn shape_content(_shape: ShapeKind) -> Element {
    rsx! {}
}

/// Text style for a button with no style of its own: centred white label.
const DEFAULT_BUTTON_TEXT: &str =
    "color:#fff;font:600 16px system-ui,sans-serif;display:flex;align-items:center;justify-content:center;width:100%;height:100%;";

fn button(env: &Env, label: &BlockLocalizedString, style: Option<&TextStyle>) -> Element {
    let text_css = style.map(css::text).unwrap_or_else(|| DEFAULT_BUTTON_TEXT.into());
    rsx! {
        button {
            r#type: "button",
            style: "all:unset;box-sizing:border-box;cursor:pointer;width:100%;height:100%;{text_css}",
            "{html::plain(&env.text(label))}"
        }
    }
}

/// A hotspot has no text, so its name is what the author wrote for it: the
/// block's alt text or label, else its feedback, else "Hotspot".
fn hotspot(env: &Env, block: &Block, shape: HotspotShape, feedback: Option<&BlockLocalizedString>) -> Element {
    let radius = if shape == HotspotShape::Circle { "border-radius:50%;" } else { "" };
    let a11y = block.base.a11y.as_ref();
    let label = a11y
        .and_then(|a| a.alt_text.as_ref().map(|t| html::plain(&env.text(t))).or(a.aria_label.clone()))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| plain_label(env, feedback));
    let label = if label.is_empty() { block.base.name.clone().unwrap_or_else(|| "Hotspot".into()) } else { label };
    // Invisible to a learner; the editor tints it so it can be found.
    let marked = if env.editing { "background:rgba(37,99,235,.12);outline:1px dashed rgba(37,99,235,.55);outline-offset:-1px;" } else { "" };
    rsx! { button { r#type: "button", "aria-label": "{label}", style: "all:unset;position:absolute;inset:0;cursor:pointer;{radius}{marked}" } }
}

/// The policy every embed runs under, prepended to the author's HTML as a
/// `<meta>` (the first policy wins; later markup can only add to it). Embeds
/// are live author HTML, so scripts, styles and https media stay, but they
/// can't submit forms or open network connections: a phishing form has
/// nowhere to send what it collects. An embed that needs the network should
/// frame its provider's page (`frame-src https:`), which runs under the
/// provider's own policy. A page that hosts the player adds its own policy
/// on top (an `srcdoc` frame inherits it): the studio's allows no inline
/// script, so embed scripts run in published players but not in the studio.
pub const EMBED_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' https:; style-src 'unsafe-inline' https:; \
img-src https: data: blob:; media-src https: data: blob:; font-src https: data:; frame-src https:; \
connect-src 'none'; form-action 'none'; base-uri 'none'";

fn embed(html: &str) -> Element {
    let doc = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{EMBED_CSP}\">{html}");
    rsx! {
        // No allow-same-origin: the embed runs in an opaque origin and can't
        // touch the player, its storage or its cookies. No allow-forms or
        // allow-top-navigation either.
        iframe { srcdoc: "{doc}", title: "Embedded content", "sandbox": "allow-scripts allow-popups", style: "width:100%;height:100%;border:0;" }
    }
}

fn scroll_panel(inner_blocks: &[Block], direction: ScrollDirection, show_scrollbar: bool, t_ms: f64) -> Element {
    let overflow = match direction {
        ScrollDirection::Vertical => "overflow-x:hidden;overflow-y:auto;",
        ScrollDirection::Horizontal => "overflow-x:auto;overflow-y:hidden;",
        ScrollDirection::Both => "overflow:auto;",
    };
    let bar = if show_scrollbar { "" } else { "scrollbar-width:none;" };
    rsx! {
        div { style: "position:absolute;inset:0;{overflow}{bar}",
            div { style: "position:relative;",
                Children { blocks: inner_blocks.to_vec(), t_ms }
            }
        }
    }
}

fn svg(env: &Env, src: &str, markup: Option<&str>) -> Element {
    // Markup is shown as an image, which can't run script.
    let url = match markup {
        Some(m) => Some(format!("data:image/svg+xml;charset=utf-8,{}", percent_encode(m))),
        None => MediaSrc::try_from(src).ok().map(|s| env.url(&s)),
    };
    rsx! {
        if let Some(u) = url {
            img { src: "{u}", alt: "", style: "width:100%;height:100%;display:block;" }
        }
    }
}

/// Grid children flow in CSS grid cells instead of their own positions.
/// The master's blocks at the master's size, scaled to the instance's box.
fn component_instance(block: &Block, master: &Component, t_ms: f64) -> Element {
    let (sx, sy) = (block.base.size.width / master.width, block.base.size.height / master.height);
    rsx! {
        div { style: "position:absolute;left:0;top:0;width:{master.width}px;height:{master.height}px;transform:scale({sx}, {sy});transform-origin:0 0;",
            Children { blocks: master.blocks.clone(), t_ms }
        }
    }
}

fn template_instance(slots: &BTreeMap<SafeKey, SlotFill>, t_ms: f64) -> Element {
    // Template layouts arrive with the templates crate; until then,
    // stack the slot contents so nothing authored is lost.
    let blocks: Vec<Block> = slots
        .values()
        .flat_map(|s| match s {
            SlotFill::One(b) => vec![(**b).clone()],
            SlotFill::Many(bs) => bs.clone(),
        })
        .collect();
    rsx! {
        div { style: "display:flex;flex-direction:column;gap:12px;width:100%;height:100%;overflow:auto;",
            for b in blocks {
                div { key: "{b.id()}", style: "position:relative;min-height:{b.base.size.height}px;",
                    BlockContent { block: b.clone(), t_ms }
                }
            }
        }
    }
}

/// YouTube or Vimeo embed URL for a watch link, or `None`.
fn embed_url(provider: VideoProvider, src: &str) -> Option<String> {
    let id_ok = |id: &str| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    match provider {
        VideoProvider::Youtube => {
            let id = src
                .split_once("v=")
                .map(|(_, r)| r.split('&').next().unwrap_or(""))
                .or_else(|| src.rsplit_once("youtu.be/").map(|(_, r)| r.split('?').next().unwrap_or("")))
                .or_else(|| src.rsplit_once("/embed/").map(|(_, r)| r.split('?').next().unwrap_or("")))?;
            id_ok(id).then(|| format!("https://www.youtube-nocookie.com/embed/{id}"))
        }
        VideoProvider::Vimeo => {
            let id = src.trim_end_matches('/').rsplit('/').next()?;
            (id_ok(id) && id.bytes().all(|b| b.is_ascii_digit())).then(|| format!("https://player.vimeo.com/video/{id}"))
        }
        VideoProvider::SelfHosted => None,
    }
}

/// A marker dot that opens a popover. A component of its own so the open
/// state is a hook at a fixed position, not one inside `BlockContent`'s match.
#[component]
fn MarkerView(uid: String, title: String, body: String, color: Option<String>) -> Element {
    let env = use_context::<Env>();
    let mut open = use_signal(|| false);
    // A marker the learner has opened shows a tick, so they can see what is left.
    let mut seen = use_signal(|| false);
    let tip = format!("tip-{uid}");
    let accent = color.unwrap_or_else(|| env.course().theme.colors.primary.to_string());
    let (fill, ring) = if seen() && !open() {
        ("#1F7A45".to_owned(), "0 4px 12px rgba(0,0,0,.3)")
    } else if open() {
        (accent, "0 0 0 4px #152033, 0 4px 12px rgba(0,0,0,.3)")
    } else {
        (accent, "0 4px 12px rgba(0,0,0,.3)")
    };
    rsx! {
        // Escape closes the popover from the dot or from a link inside it.
        div {
            style: "display:contents;",
            onkeydown: move |e| if open() && e.key() == Key::Escape {
                e.stop_propagation();
                open.set(false);
            },
            button {
                r#type: "button",
                "aria-expanded": "{open}",
                "aria-controls": if open() { Some(tip.clone()) } else { None },
                "aria-label": if seen() { format!("{title} (viewed)") } else { title.clone() },
                style: "all:unset;cursor:pointer;box-sizing:border-box;width:100%;height:100%;border:3px solid #fff;border-radius:50%;background:{fill};box-shadow:{ring};display:flex;align-items:center;justify-content:center;color:#fff;",
                onclick: move |_| {
                    open.toggle();
                    seen.set(true);
                },
                if seen() {
                    svg { width: "60%", height: "60%", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2.6", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                        path { d: "M5 12.5l4.5 4.5L19 7.5" }
                    }
                }
            }
            if open() {
                div {
                    id: "{tip}",
                    role: "tooltip",
                    style: "position:absolute;top:calc(100% + 10px);left:0;width:max-content;max-width:320px;min-width:200px;padding:14px 16px;background:#fff;color:#152033;border:1px solid #D5DBE4;border-radius:8px;box-shadow:0 12px 32px rgba(21,32,51,.25);z-index:10;font:16px/1.5 system-ui,sans-serif;",
                    strong { style: "display:block;font-size:18px;margin-bottom:4px;", "{title}" }
                    div { style: "color:#45526A;", dangerous_inner_html: "{body}" }
                }
            }
        }
    }
}

/// Slider and dial: a range input that writes its bound variable.
#[component]
fn RangeControl(min: f64, max: f64, step: f64, initial: f64, variable: Option<Id>, label: String, show_value: bool, accent: String) -> Element {
    let env = use_context::<Env>();
    let mut value = use_signal(|| initial);
    rsx! {
        label {
            style: "display:flex;flex-direction:column;gap:4px;width:100%;height:100%;justify-content:center;font:14px system-ui,sans-serif;",
            if !label.is_empty() { span { "{label}" } }
            input {
                r#type: "range",
                min: "{min}",
                max: "{max}",
                step: "{step}",
                value: "{value}",
                style: "width:100%;accent-color:{accent};",
                // Arrow keys change the value; they are not slide navigation.
                onkeydown: move |e| e.stop_propagation(),
                oninput: move |e| {
                    if let Ok(v) = e.value().parse::<f64>() {
                        value.set(v);
                        if let Some(var) = &variable {
                            env.emit.call(BlockEvent::Input { variable: var.clone(), value: ScalarValue::Number(v) });
                        }
                    }
                },
            }
            if show_value { span { "{value}" } }
        }
    }
}

#[component]
fn Children(blocks: Vec<Block>, t_ms: f64, flow_parent: Option<FlowParent>) -> Element {
    rsx! {
        for child in blocks.iter() {
            BlockView { key: "{child.id()}", block: child.clone(), t_ms, timeline: None, flow_parent }
        }
    }
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b' ' | b'=' | b':' | b'/' | b',' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_embeds() {
        assert_eq!(
            embed_url(VideoProvider::Youtube, "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1").as_deref(),
            Some("https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ")
        );
        assert_eq!(
            embed_url(VideoProvider::Youtube, "https://youtu.be/dQw4w9WgXcQ").as_deref(),
            Some("https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ")
        );
        assert_eq!(embed_url(VideoProvider::Youtube, "https://youtu.be/x\"><script>"), None);
        assert_eq!(embed_url(VideoProvider::Vimeo, "https://vimeo.com/76979871").as_deref(), Some("https://player.vimeo.com/video/76979871"));
    }

    #[test]
    fn svg_markup_is_encoded() {
        let e = percent_encode("<svg onload=\"x\">#</svg>");
        assert!(!e.contains(['<', '>', '"', '#']), "{e}");
    }
}
