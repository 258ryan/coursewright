//! The contextual Format tab: fill, outline, size, position and rotation of
//! the selected blocks, plus the full Format pane.

use dioxus::prelude::*;
use scormcraft_core::schema::BlockKind;
use scormcraft_core::{Color, MediaSrc};

use super::home::ArrangeGroup;
use super::{Big, BigUpload, ColorPick, Group, NumberBox, Stack};
use crate::editor::{actions, alpha};
use crate::editor::ui::Ui;
use crate::editor::Doc;
use crate::i18n::{mark, tr};
use crate::trf;

/// Border width and radius bounds, as `scormcraft-core` validates them.
const MAX_BORDER_WIDTH: f64 = 100.0;
const MAX_BORDER_RADIUS: f64 = 1000.0;

#[component]
pub fn FormatTab() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let blocks = actions::selected_blocks(doc);
    let Some(b) = blocks.first().cloned() else { return rsx! {} };
    let fill = b.base.fill.clone().or_else(|| b.kind.default_fill()).map(|c| c.to_string()).unwrap_or_default();
    let border = b.base.border.clone().unwrap_or_default();
    let is_picture = matches!(b.kind, BlockKind::Image { .. });
    let pane = (ui.format_pane)();
    let theme = doc.course.read().theme.colors.clone();
    let (fill_theme, line_theme) = (theme.clone(), theme.clone());
    let see_through = alpha::transparency(&fill, &theme);
    rsx! {
        if is_picture {
            Group { label: mark("Adjust"),
                BigUpload { icon: "picture", label: tr("Change Picture"), accept: "image/*", on_pick: move |e| replace_picture(doc, e) }
            }
        }
        Group { label: mark("Styles"),
            Stack {
                ColorPick { icon: "fill", label: tr("Fill"), value: fill.clone(),
                    on_pick: move |hex: String| if let Ok(c) = Color::try_from(hex) { actions::patch_selected(doc, "fill", move |x| x.base.fill = Some(c.clone())) } }
                ColorPick { icon: "border", label: tr("Outline"), value: border.color.to_string(),
                    on_pick: move |hex: String| if let Ok(c) = Color::try_from(hex) { actions::patch_selected(doc, "border.color", move |x| x.base.border.get_or_insert_with(Default::default).color = c.clone()) } }
            }
            Stack {
                NumberBox { label: tr("Outline"), unit: "px", value: border.width,
                    on_change: move |v: f64| actions::patch_selected(doc, "border.width", move |x| x.base.border.get_or_insert_with(Default::default).width = v.clamp(0.0, MAX_BORDER_WIDTH)) }
                NumberBox { label: tr("Corners"), unit: "px", value: border.radius,
                    on_change: move |v: f64| actions::patch_selected(doc, "border.radius", move |x| x.base.border.get_or_insert_with(Default::default).radius = v.clamp(0.0, MAX_BORDER_RADIUS)) }
                NumberBox { label: tr("Fill transparency"), unit: "%", value: see_through,
                    on_change: move |v: f64| if let Ok(c) = Color::try_from(alpha::with_transparency(&fill, v, &fill_theme)) { actions::patch_selected(doc, "fill", move |x| x.base.fill = Some(c.clone())) } }
                NumberBox { label: tr("Outline transparency"), unit: "%", value: alpha::transparency(border.color.as_str(), &line_theme),
                    on_change: move |v: f64| {
                        let theme = theme.clone();
                        actions::patch_selected(doc, "border.color", move |x| {
                            let b = x.base.border.get_or_insert_with(Default::default);
                            if let Ok(c) = Color::try_from(alpha::with_transparency(b.color.as_str(), v, &theme)) { b.color = c; }
                        })
                    } }
                NumberBox { label: tr("Opacity"), unit: "%", value: b.base.opacity * 100.0,
                    on_change: move |v: f64| actions::patch_selected(doc, "opacity", move |x| x.base.opacity = (v / 100.0).clamp(0.0, 1.0)) }
            }
        }
        ArrangeGroup {}
        Group { label: mark("Size and Position"),
            Stack {
                NumberBox { label: tr("Width"), unit: "px", value: b.base.size.width,
                    on_change: move |v: f64| actions::patch_selected(doc, "size.width", move |x| x.base.size.width = v.max(1.0)) }
                NumberBox { label: tr("Height"), unit: "px", value: b.base.size.height,
                    on_change: move |v: f64| actions::patch_selected(doc, "size.height", move |x| x.base.size.height = v.max(1.0)) }
                NumberBox { label: tr("Rotate"), unit: "°", value: b.base.rotation,
                    on_change: move |v: f64| actions::patch_selected(doc, "rotation", move |x| x.base.rotation = v.rem_euclid(360.0)) }
            }
            Stack {
                NumberBox { label: tr("Left"), unit: "px", value: b.base.position.x,
                    on_change: move |v: f64| actions::patch_selected(doc, "position.x", move |x| x.base.position.x = v) }
                NumberBox { label: tr("Top"), unit: "px", value: b.base.position.y,
                    on_change: move |v: f64| actions::patch_selected(doc, "position.y", move |x| x.base.position.y = v) }
            }
        }
        Group { label: mark("Pane"),
            Big { icon: "format-pane", label: tr("Format Pane"), active: pane, title: tr("Every setting for the selection"), onclick: move |_| ui.format_pane.toggle() }
        }
    }
}

/// Upload a new file and point the selected picture at it.
pub(super) async fn replace_picture(doc: Doc, e: FormEvent) {
    let Some(file) = e.files().into_iter().next() else { return };
    let mime = file.content_type().unwrap_or_else(|| "application/octet-stream".into());
    let Ok(bytes) = file.read_bytes().await else { return };
    let tenant = doc.tenant.peek().clone();
    match crate::api::upload_asset(&tenant, &file.name(), &mime, bytes.to_vec()).await {
        Ok(asset) => {
            let Ok(src) = MediaSrc::try_from(asset.path.to_string()) else { return };
            actions::patch_selected_once(doc, "src", move |x| if let BlockKind::Image { src: s, .. } = &mut x.kind { *s = src.clone() });
        }
        Err(err) => {
            let mut last_error = doc.last_error;
            last_error.set(Some(trf!("Upload failed: {error}", error = err.describe())))
        }
    }
}
