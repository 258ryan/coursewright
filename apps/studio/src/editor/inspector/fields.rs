//! The inspector's field widgets. Each reports every change through
//! `on_change` and the end of an edit (blur) through `on_done`, which seals
//! the undo step. Key presses stop here, so typing never reaches the
//! editor's shortcuts.

use dioxus::prelude::*;
use scormcraft_core::schema::Localized;
use scormcraft_core::Color;

use crate::i18n::tr;
use crate::trf;

#[component]
pub(crate) fn NumberField(label: String, value: f64, on_change: EventHandler<f64>, on_done: EventHandler<()>, step: Option<f64>) -> Element {
    rsx! {
        label { class: "studio-field",
            span { "{label}" }
            input {
                r#type: "number",
                step: "{step.unwrap_or(1.0)}",
                value: "{(value * 100.0).round() / 100.0}",
                oninput: move |e| if let Ok(v) = e.value().parse::<f64>() { if v.is_finite() { on_change.call(v) } },
                onblur: move |_| on_done.call(()),
                onkeydown: move |e| e.stop_propagation(),
            }
        }
    }
}

#[component]
pub(crate) fn TextField(label: String, value: String, on_change: EventHandler<String>, on_done: EventHandler<()>, multiline: Option<bool>) -> Element {
    rsx! {
        label { class: "studio-field wide",
            span { "{label}" }
            if multiline.unwrap_or(false) {
                textarea {
                    rows: "5",
                    value: "{value}",
                    oninput: move |e| on_change.call(e.value()),
                    onblur: move |_| on_done.call(()),
                    onkeydown: move |e| e.stop_propagation(),
                }
            } else {
                input {
                    r#type: "text",
                    value: "{value}",
                    oninput: move |e| on_change.call(e.value()),
                    onblur: move |_| on_done.call(()),
                    onkeydown: move |e| e.stop_propagation(),
                }
            }
        }
    }
}

/// How a theme colour reference such as `var(--pd-text-light)` reads to a
/// person: "Theme text light". The stored value is unchanged (course files,
/// theme packs and exports all use the `--pd-` names); only what is shown.
pub(crate) fn theme_color_label(value: &str) -> Option<String> {
    let key = value.strip_prefix("var(--pd-")?.strip_suffix(')')?;
    let role = match key {
        "primary" => tr("accent").to_owned(),
        "accent" => tr("highlight").to_owned(),
        "text" => tr("text").to_owned(),
        "background" => tr("background").to_owned(),
        "surface" => tr("surface").to_owned(),
        "tint" => tr("tint").to_owned(),
        "text-light" => tr("text light").to_owned(),
        k => k.replace('-', " "),
    };
    Some(trf!("Theme {role}", role = role))
}

/// The colour a value stands for as `#rrggbb`, following a theme reference
/// into `theme`; `None` when it isn't a plain hex colour in the end.
pub(crate) fn resolved_hex(value: &str, colors: &scormcraft_core::schema::ThemeColors) -> Option<String> {
    let mut s = value.to_owned();
    if let Some(key) = s.strip_prefix("var(--pd-").and_then(|r| r.strip_suffix(')')).map(str::to_owned) {
        s = colors.vars().into_iter().find(|(k, _)| *k == key)?.1.as_str().to_owned();
    }
    (s.len() == 7 && s.starts_with('#')).then_some(s)
}

/// What a colour field shows for `value`: the text (a theme colour by its
/// name) and the `#rrggbb` its swatch and picker take.
pub(crate) fn color_view(value: Option<&Color>, colors: &scormcraft_core::schema::ThemeColors) -> (String, String) {
    let text = value.map(|c| theme_color_label(c.as_str()).unwrap_or_else(|| c.to_string())).unwrap_or_default();
    let hex = value.and_then(|c| resolved_hex(c.as_str(), colors)).unwrap_or_else(|| "#000000".into());
    (text, hex)
}

/// A colour as text (any allowed CSS colour) with a picker for hex values.
/// A theme colour shows by its name ("Theme text") with the colour it
/// currently resolves to, never as `var(...)`.
#[component]
pub(super) fn ColorField(label: String, value: Option<Color>, on_change: EventHandler<Option<Color>>, on_done: EventHandler<()>) -> Element {
    let doc = use_context::<crate::editor::Doc>();
    let theme = doc.course.read().theme.clone();
    let theme_name = value.as_ref().and_then(|c| theme_color_label(c.as_str()));
    let mut text = use_signal(|| color_view(value.as_ref(), &theme.colors).0);
    let is_name = theme_name.as_deref() == Some(text().as_str());
    let valid = text().is_empty() || is_name || Color::try_from(text().as_str()).is_ok();
    let hex = value.as_ref().and_then(|c| crate::editor::alpha::split(c.as_str(), &theme.colors)).map_or_else(|| "#000000".into(), |(hex, _)| hex);
    rsx! {
        label { class: "studio-field",
            span { "{label}" }
            div { class: "studio-color",
                input {
                    r#type: "color",
                    value: "{hex}",
                    "aria-label": trf!("{label} picker", label = label),
                    oninput: {
                        let (old, colors) = (value.as_ref().map(ToString::to_string).unwrap_or_default(), theme.colors.clone());
                        move |e: FormEvent| {
                            let picked = crate::editor::alpha::keep(&old, &e.value(), &colors);
                            text.set(picked.clone());
                            on_change.call(Color::try_from(picked).ok());
                        }
                    },
                    onchange: move |_| on_done.call(()),
                }
                input {
                    r#type: "text",
                    class: if valid { "" } else { "invalid" },
                    "aria-invalid": if valid { "false" } else { "true" },
                    placeholder: tr("none"),
                    title: if is_name { tr("A colour from the course theme: it changes when the theme does. Type a colour to replace it.") } else { "" },
                    value: "{text}",
                    oninput: move |e| {
                        let v = e.value();
                        text.set(v.clone());
                        if v.trim().is_empty() {
                            on_change.call(None);
                        } else if let Ok(c) = Color::try_from(v.trim()) {
                            on_change.call(Some(c));
                        }
                    },
                    onblur: move |_| on_done.call(()),
                    onkeydown: move |e| e.stop_propagation(),
                }
            }
        }
    }
}

#[component]
pub(crate) fn Check(label: String, value: bool, on_change: EventHandler<bool>) -> Element {
    rsx! {
        label { class: "studio-check",
            input { r#type: "checkbox", checked: value, onchange: move |e| on_change.call(e.checked()) }
            span { "{label}" }
        }
    }
}

/// Set the text for `locale`, ignoring a locale code that isn't valid.
pub(super) fn set_text<const N: usize>(s: &mut Localized<N>, locale: &str, text: String) {
    if let Ok(k) = scormcraft_core::LocaleKey::try_from(locale) {
        s.0.insert(k, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::schema::ThemeColors;

    #[test]
    fn theme_references_read_as_names_not_css() {
        assert_eq!(theme_color_label("var(--pd-text)").as_deref(), Some("Theme text"));
        assert_eq!(theme_color_label("var(--pd-text-light)").as_deref(), Some("Theme text light"));
        assert_eq!(theme_color_label("var(--pd-primary)").as_deref(), Some("Theme accent"));
        assert_eq!(theme_color_label("#ff0000"), None);
        for k in ["text", "primary", "accent", "background", "surface", "tint", "text-light"] {
            let label = theme_color_label(&format!("var(--pd-{k})")).unwrap();
            assert!(!label.contains("var(") && !label.contains("--pd"), "{label}");
        }
    }

    #[test]
    fn a_theme_reference_resolves_to_the_themes_colour() {
        let theme = ThemeColors { text: Color::hex("#123456"), ..ThemeColors::default() };
        assert_eq!(resolved_hex("var(--pd-text)", &theme).as_deref(), Some("#123456"));
        assert_eq!(resolved_hex("#abcdef", &theme).as_deref(), Some("#abcdef"));
        assert_eq!(resolved_hex("transparent", &theme), None);
    }

    #[test]
    fn the_background_field_never_shows_var() {
        let colors = ThemeColors { text: Color::hex("#123456"), ..ThemeColors::default() };
        let (text, hex) = color_view(Some(&Color::hex("var(--pd-text)")), &colors);
        assert_eq!((text.as_str(), hex.as_str()), ("Theme text", "#123456"));
        assert!(!text.contains("var("));
        let (text, hex) = color_view(Some(&Color::hex("#abcdef")), &colors);
        assert_eq!((text.as_str(), hex.as_str()), ("#abcdef", "#abcdef"));
        assert_eq!(color_view(None, &colors).0, "");
    }
}
