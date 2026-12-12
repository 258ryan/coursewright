//! Player chrome: the regions and the widgets a layout puts in them.

use crate::i18n::tr;
use dioxus::prelude::*;
use scormcraft_core::schema::{LocalizedString, ProgressStyle, RegionName, Widget};
use scormcraft_core::MediaSrc;
use scormcraft_player::Input;
use scormcraft_render::css::{Assets, BaseUrl};

use crate::app::Ctl;
use crate::icons::{self, Icon, PauseIcon, PlayIcon};
use crate::panels;
use crate::shell::{Exit, Panel, Shell};

/// Enter and Space belong to the focused button: they activate it, and are
/// not also a key press for the course's triggers.
pub fn activation_stays_here(e: KeyboardEvent) {
    if matches!(e.key(), Key::Enter) || matches!(e.key(), Key::Character(ref c) if c == " ") {
        e.stop_propagation();
    }
}

/// Speeds the speed button steps through.
const SPEEDS: [f64; 5] = [1.0, 1.25, 1.5, 2.0, 0.75];

/// The speed after `current` in [`SPEEDS`].
pub fn next_speed(current: f64) -> f64 {
    let at = SPEEDS.iter().position(|s| (s - current).abs() < 1e-6).unwrap_or(SPEEDS.len() - 1);
    SPEEDS[(at + 1) % SPEEDS.len()]
}

/// `1×`, `1.25×`.
fn speed_label(speed: f64) -> String {
    format!("{speed}×")
}

/// A row of widgets: a top or bottom bar, or the overlay. A progress strip
/// goes under the row, across its whole width.
#[component]
pub fn Bar(region: RegionName, widgets: Vec<Widget>) -> Element {
    let phone = *use_context::<Shell>().phone.read();
    // On a phone a progress bar has no room beside the title: it is a strip.
    let is_strip = |w: &Widget| match w {
        Widget::Progress { style: ProgressStyle::Strip, .. } => true,
        Widget::Progress { style: ProgressStyle::Bar, .. } => phone,
        _ => false,
    };
    let (strips, row): (Vec<_>, Vec<_>) = widgets.into_iter().partition(is_strip);
    if row.is_empty() && strips.is_empty() {
        return rsx! {};
    }
    let name = format!("{region:?}").to_lowercase();
    let class = format!("scormcraft-bar scormcraft-{name}");
    let inner = rsx! {
        div { class: "scormcraft-row",
            for (i , w) in row.into_iter().enumerate() {
                WidgetView { key: "{i}", widget: w, region }
            }
        }
        for (i , w) in strips.into_iter().enumerate() {
            WidgetView { key: "s{i}", widget: w, region }
        }
    };
    match region {
        RegionName::Top => rsx! {
            header { class: "{class}", onkeydown: activation_stays_here, {inner} }
        },
        RegionName::Bottom => rsx! {
            div { class: "{class}", role: "group", "aria-label": tr("Playback and navigation"), onkeydown: activation_stays_here, {inner} }
        },
        _ => rsx! {
            div { class: "{class}", role: "group", "aria-label": tr("Player controls"), onkeydown: activation_stays_here, {inner} }
        },
    }
}

#[component]
pub fn WidgetView(widget: Widget, region: RegionName) -> Element {
    match widget {
        Widget::Title { subtitle } => rsx! { TitleView { subtitle } },
        Widget::Logo => rsx! { LogoView {} },
        Widget::Badge => rsx! { BadgeView {} },
        Widget::Progress { style, label } => rsx! { ProgressView { style, label } },
        Widget::SlideCounter => rsx! { CounterView {} },
        Widget::PanelToggle { target } => rsx! { ToggleView { target } },
        Widget::Back { label } => rsx! { NavButton { next: false, label } },
        Widget::Next { label } => rsx! { NavButton { next: true, label } },
        Widget::Submit { label } => rsx! { SubmitButton { label } },
        Widget::Exit { label } => rsx! { ExitButton { label } },
        Widget::PlayPause => rsx! { PlayPauseButton {} },
        Widget::Replay => rsx! { ReplayButton {} },
        Widget::Volume => rsx! { VolumeControl {} },
        Widget::Speed => rsx! { SpeedButton {} },
        Widget::Cc => rsx! { CaptionsButton {} },
        Widget::Seekbar => rsx! { Seekbar {} },
        Widget::NarrationPrompt => rsx! { NarrationPrompt {} },
        Widget::Spacer => rsx! { div { class: "scormcraft-spacer" } },
        panel => match Panel::of(&panel) {
            // In a side region a panel is a tab; anywhere else, a button.
            Some(p) if !matches!(region, RegionName::Left | RegionName::Right) => rsx! { PanelButton { panel: p } },
            _ => rsx! {},
        },
    }
}

/// A button's text: the author's in the learner's language, else `default`.
fn label_of(ctl: &Ctl, label: &Option<LocalizedString>, default: &str) -> String {
    let text = label.as_ref().map(|l| ctl.text(l)).unwrap_or_default();
    if text.is_empty() { default.to_owned() } else { text }
}

#[component]
fn TitleView(subtitle: bool) -> Element {
    let ctl = use_context::<Ctl>();
    let title = ctl.text(&ctl.engine.read().course().metadata.title);
    let slide = ctl.engine.read().current_slide().base.name.clone();
    rsx! {
        div { class: "scormcraft-title",
            strong { "{title}" }
            if subtitle {
                span { class: "scormcraft-subtitle", "{slide}" }
            }
        }
    }
}

#[component]
fn LogoView() -> Element {
    let ctl = use_context::<Ctl>();
    let src: Option<MediaSrc> = ctl.engine.read().course().theme.logo.clone();
    let Some(src) = src else { return rsx! {} };
    let url = BaseUrl(ctl.base.read().clone()).url(&src);
    rsx! { img { class: "scormcraft-logo", src: "{url}", alt: "" } }
}

#[component]
fn BadgeView() -> Element {
    let ctl = use_context::<Ctl>();
    if !ctl.engine.read().state().completed {
        return rsx! {};
    }
    rsx! { span { class: "scormcraft-badge", {tr("Complete")} } }
}

/// Slides visited, slides in all, and the share visited as a percentage.
fn progress(ctl: &Ctl) -> (usize, usize, f64) {
    let engine = ctl.engine.read();
    let total = engine.course().slides().count().max(1);
    let visited = engine.state().visited.len().min(total);
    (visited, total, visited as f64 / total as f64 * 100.0)
}

/// Most steps drawn one by one; past it a bar is clearer.
const MAX_STEPS: usize = 40;

#[component]
fn ProgressView(style: ProgressStyle, label: bool) -> Element {
    let ctl = use_context::<Ctl>();
    let shell = use_context::<Shell>();
    let (visited, total, pct) = progress(&ctl);
    let now = pct.round();
    // A phone has no room for a bar beside the title: it goes under the bar.
    let style = if matches!(style, ProgressStyle::Bar) && *shell.phone.read() { ProgressStyle::Strip } else { style };
    match style {
        ProgressStyle::Strip => rsx! {
            div { class: "scormcraft-progress strip", role: "progressbar", "aria-label": tr("Course progress"), "aria-valuenow": "{now}", "aria-valuemin": "0", "aria-valuemax": "100",
                div { style: "width:{pct}%;" }
            }
        },
        ProgressStyle::Text => rsx! { span { class: "scormcraft-progress-text", {trf!("{percent}% complete", percent = now)} } },
        ProgressStyle::Steps if total <= MAX_STEPS => rsx! {
            div { class: "scormcraft-progress steps", role: "progressbar", "aria-label": tr("Course progress"), "aria-valuenow": "{now}", "aria-valuemin": "0", "aria-valuemax": "100",
                for i in 0..total {
                    span { key: "{i}", class: if i < visited { "done" } else { "" } }
                }
            }
        },
        _ => rsx! {
            div { class: "scormcraft-progress-group",
                div { class: "scormcraft-progress", role: "progressbar", "aria-label": tr("Course progress"), "aria-valuenow": "{now}", "aria-valuemin": "0", "aria-valuemax": "100",
                    div { style: "width:{pct}%;" }
                }
                if label {
                    span { class: "scormcraft-progress-label", {trf!("{percent}% complete", percent = now)} }
                }
            }
        },
    }
}

#[component]
fn CounterView() -> Element {
    let ctl = use_context::<Ctl>();
    let engine = ctl.engine.read();
    let total = engine.course().slides().count().max(1);
    let at = (engine.state().position + 1).min(total);
    drop(engine);
    rsx! { span { class: "scormcraft-counter", "aria-label": trf!("Slide {at} of {total}", at = at, total = total), "{at} / {total}" } }
}

#[component]
fn ToggleView(target: RegionName) -> Element {
    let shell = use_context::<Shell>();
    let ctl = use_context::<Ctl>();
    let layout = shell.layout();
    let panels = panels::available(&ctl, &layout.region(target).widgets);
    // A region with nothing to show has nothing to open.
    if panels.is_empty() {
        return rsx! {};
    }
    let open = shell.is_open(target);
    let side = format!("{target:?}").to_lowercase();
    rsx! {
        button {
            r#type: "button",
            id: Shell::toggle_id(target),
            class: "scormcraft-icon",
            "aria-label": if panels.len() == 1 { panels[0].label() } else { tr("Course menu and panels") },
            "aria-expanded": "{open}",
            "aria-controls": "scormcraft-side-{side}",
            onclick: move |_| shell.toggle(target),
            Icon { path: icons::MENU }
        }
    }
}

#[component]
fn PanelButton(panel: Panel) -> Element {
    let ctl = use_context::<Ctl>();
    let mut shell = use_context::<Shell>();
    if !panels::is_available(&ctl, panel) {
        return rsx! {};
    }
    rsx! {
        button {
            r#type: "button",
            class: "scormcraft-button secondary scormcraft-panel-button",
            "aria-haspopup": "dialog",
            onclick: move |_| shell.popup.set(Some(panel)),
            Icon { path: panel.icon(), size: 18 }
            span { class: "scormcraft-label", "{panel.label()}" }
        }
    }
}

#[component]
fn NavButton(next: bool, label: Option<LocalizedString>) -> Element {
    let ctl = use_context::<Ctl>();
    let text = label_of(&ctl, &label, if next { tr("Next") } else { tr("Back") });
    // A decision waiting for its answer has Submit where Next goes, as in
    // Storyline.
    let pick = next.then(|| ctl.engine.read().pick_to_submit()).flatten();
    if let Some((id, picked)) = pick {
        let submit = crate::quiz::theme_submit_label(&ctl).unwrap_or_else(|| tr("Submit").into());
        return rsx! {
            button { r#type: "button", class: "scormcraft-button scormcraft-submit",
                onclick: move |_| {
                    if picked.is_empty() {
                        let mut toast = ctl.toast;
                        toast.set(Some(crate::app::Toast { text: tr("Please answer before submitting.").into(), style: scormcraft_core::schema::FeedbackStyle::Info }));
                    } else {
                        ctl.send(Input::Submit { id: id.clone(), answer: scormcraft_player::Answer::Choices(picked.clone()) });
                    }
                },
                "{submit}"
            }
        };
    }
    if next {
        rsx! {
            button { r#type: "button", class: "scormcraft-button scormcraft-next", "aria-label": if label.is_some() { None } else { Some(tr("Next slide")) },
                onclick: move |_| ctl.send(Input::Next),
                span { class: "scormcraft-label", "{text}" }
                Icon { path: icons::NEXT, size: 18, stroke: 2.2 }
            }
        }
    } else {
        rsx! {
            button { r#type: "button", class: "scormcraft-button secondary scormcraft-back", "aria-label": if label.is_some() { None } else { Some(tr("Previous slide")) },
                onclick: move |_| ctl.send(Input::Prev),
                Icon { path: icons::PREV, size: 18, stroke: 2.2 }
                span { class: "scormcraft-label", "{text}" }
            }
        }
    }
}

#[component]
fn SubmitButton(label: Option<LocalizedString>) -> Element {
    let ctl = use_context::<Ctl>();
    // Nothing to submit on a slide without questions.
    if ctl.engine.read().slide_questions().is_empty() {
        return rsx! {};
    }
    // The chrome's own label, else the theme's, else "Submit".
    let fallback = crate::quiz::theme_submit_label(&ctl).unwrap_or_else(|| tr("Submit").into());
    let text = label_of(&ctl, &label, &fallback);
    rsx! {
        button { r#type: "button", class: "scormcraft-button scormcraft-submit", onclick: move |_| ctl.submit_all(), "{text}" }
    }
}

#[component]
fn ExitButton(label: Option<LocalizedString>) -> Element {
    let ctl = use_context::<Ctl>();
    let mut shell = use_context::<Shell>();
    let text = label_of(&ctl, &label, tr("Exit"));
    rsx! {
        button { r#type: "button", class: "scormcraft-button secondary scormcraft-exit", "aria-label": tr("Exit course"), onclick: move |_| shell.exit.set(Exit::Asking),
            Icon { path: icons::EXIT, size: 18 }
            span { class: "scormcraft-label", "{text}" }
        }
    }
}

#[component]
fn PlayPauseButton() -> Element {
    let ctl = use_context::<Ctl>();
    let engine = ctl.engine.read();
    // The slide is running unless something has stopped its clock.
    let playing = engine.narration_running();
    let ended = engine.state().ended;
    drop(engine);
    let label = if playing { tr("Pause") } else { tr("Play") };
    rsx! {
        button {
            r#type: "button",
            class: "scormcraft-round scormcraft-play",
            "aria-label": "{label}",
            onclick: move |_| {
                if ended {
                    ctl.send(Input::Replay);
                } else {
                    ctl.send(if playing { Input::Pause } else { Input::Resume });
                }
            },
            if playing {
                PauseIcon {}
            } else {
                PlayIcon {}
            }
        }
    }
}

#[component]
fn ReplayButton() -> Element {
    let ctl = use_context::<Ctl>();
    rsx! {
        button { r#type: "button", class: "scormcraft-round plain", "aria-label": tr("Replay slide"), onclick: move |_| ctl.send(Input::Replay),
            Icon { path: icons::REPLAY }
        }
    }
}

#[component]
fn VolumeControl() -> Element {
    let ctl = use_context::<Ctl>();
    let muted = *ctl.muted.read();
    let volume = *ctl.volume.read();
    let shown = if muted { 0.0 } else { volume };
    rsx! {
        div { class: "scormcraft-volume",
            button {
                r#type: "button",
                class: "scormcraft-round plain",
                "aria-label": tr("Volume"),
                "aria-pressed": "{muted}",
                title: if muted { tr("Unmute") } else { tr("Mute") },
                onclick: move |_| ctl.set_muted(!muted),
                Icon { path: if muted || volume == 0.0 { icons::MUTED } else { icons::VOLUME } }
            }
            input {
                r#type: "range",
                class: "scormcraft-range",
                min: "0",
                max: "100",
                step: "5",
                value: "{(shown * 100.0).round()}",
                "aria-label": tr("Volume level"),
                onkeydown: move |e| e.stop_propagation(),
                oninput: move |e| {
                    if let Ok(v) = e.value().parse::<f64>() {
                        ctl.set_volume(v / 100.0);
                    }
                },
            }
        }
    }
}

#[component]
fn SpeedButton() -> Element {
    let ctl = use_context::<Ctl>();
    let speed = *ctl.speed.read();
    let label = speed_label(speed);
    rsx! {
        button {
            r#type: "button",
            class: "scormcraft-pill-button",
            "aria-label": trf!("Playback speed {speed}", speed = label),
            onclick: move |_| ctl.set_speed(next_speed(speed)),
            "{label}"
        }
    }
}

#[component]
fn CaptionsButton() -> Element {
    let ctl = use_context::<Ctl>();
    let engine = ctl.engine.read();
    let (has, on) = (engine.has_captions(), engine.captions_on());
    drop(engine);
    if !has {
        return rsx! {};
    }
    rsx! {
        button {
            r#type: "button",
            class: "scormcraft-pill-button scormcraft-cc",
            "aria-label": tr("Subtitles"),
            "aria-pressed": "{on}",
            onclick: move |_| ctl.send(Input::SetCaptions { on: !on }),
            "CC"
        }
    }
}

#[component]
fn Seekbar() -> Element {
    let ctl = use_context::<Ctl>();
    let engine = ctl.engine.read();
    let length = engine.slide_length_ms();
    let at = engine.state().slide_ms.min(length);
    drop(engine);
    let pct = if length > 0.0 { at / length * 100.0 } else { 0.0 };
    rsx! {
        input {
            r#type: "range",
            class: "scormcraft-range scormcraft-seekbar",
            style: "--scormcraft-fill:{pct}%;",
            min: "0",
            max: "{length.round()}",
            step: "100",
            value: "{at.round()}",
            disabled: length <= 0.0,
            "aria-label": tr("Slide position"),
            "aria-valuetext": "{format_clock(at)} of {format_clock(length)}",
            onkeydown: move |e| e.stop_propagation(),
            oninput: move |e| {
                if let Ok(ms) = e.value().parse::<f64>() {
                    ctl.send(Input::Seek { ms });
                }
            },
        }
    }
}

/// `m:ss` for a time in ms.
pub fn format_clock(ms: f64) -> String {
    let s = (ms / 1000.0).floor().max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[component]
fn NarrationPrompt() -> Element {
    let ctl = use_context::<Ctl>();
    if !*ctl.narration.prompt.read() {
        return rsx! {};
    }
    rsx! {
        button { r#type: "button", class: "scormcraft-button secondary", onclick: move |_| ctl.play_narration(), {tr("Play narration")} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_button_cycles_and_comes_back() {
        let mut s = 1.0;
        let mut seen = vec![s];
        for _ in 0..SPEEDS.len() {
            s = next_speed(s);
            seen.push(s);
        }
        assert_eq!(seen, [1.0, 1.25, 1.5, 2.0, 0.75, 1.0]);
        // A speed that is not on the list starts the cycle over.
        assert_eq!(next_speed(3.0), 1.0);
        assert_eq!(speed_label(1.25), "1.25×");
        assert_eq!(speed_label(1.0), "1×");
    }

    #[test]
    fn clocks_read_minutes_and_seconds() {
        assert_eq!(format_clock(0.0), "0:00");
        assert_eq!(format_clock(65_900.0), "1:05");
        assert_eq!(format_clock(-5.0), "0:00");
    }
}
