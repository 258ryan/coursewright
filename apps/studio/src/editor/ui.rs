//! The editor's view state: what's open and how it's shown. None of it is
//! saved with the course.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use scormcraft_core::schema::Block;
use scormcraft_core::Id;

use crate::i18n::tr;
use super::ribbon::TabId;
use super::triggers::TriggerDraft;

/// A floating panel opened from the toolbar. `Format` needs a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Design,
    Transitions,
    Format,
}

impl Panel {
    pub fn label(self) -> &'static str {
        match self {
            Panel::Design => tr("Design"),
            Panel::Transitions => tr("Transitions"),
            Panel::Format => tr("Format"),
        }
    }
}

/// Canvas zoom: fitted to the window, or a fixed percentage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    Fit,
    Percent(u32),
}

/// Zoom steps offered by the status bar's − and + buttons.
pub const ZOOM_STEPS: [u32; 9] = [25, 33, 50, 66, 75, 100, 125, 150, 200];

/// A pane that can be popped out into a window of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Popout {
    Notes,
    Layers,
    Timeline,
    Format,
}

#[derive(Clone, Copy)]
pub struct Ui {
    /// Panes out in windows of their own (see `popout.rs`).
    pub popped: Signal<BTreeSet<Popout>>,
    /// The floating panel under the toolbar, if one is open.
    pub panel: Signal<Option<Panel>>,
    /// The File backstage covers the editor while open.
    pub backstage: Signal<bool>,
    pub format_pane: Signal<bool>,
    /// The Triggers pane on the right, in place of the Format pane.
    pub triggers_pane: Signal<bool>,
    /// The trigger being edited in the dialog, if one is open.
    pub trigger_editor: Signal<Option<TriggerDraft>>,
    pub variables_dialog: Signal<bool>,
    /// Help > About SCORMCraft is open.
    pub about_dialog: Signal<bool>,
    /// The Google Fonts picker is open.
    pub google_fonts: Signal<bool>,
    pub notes: Signal<bool>,
    pub timeline: Signal<bool>,
    pub zoom: Signal<Zoom>,
    /// The zoom the canvas actually painted at, for the status bar.
    pub painted_zoom: Signal<f64>,
    /// The timeline playhead in ms. While set, the canvas shows the slide at
    /// that moment instead of every block at rest.
    pub playhead: Signal<Option<f64>>,
    pub playing: Signal<bool>,
    /// Where playing stops early, in ms, while previewing one effect.
    pub play_until: Signal<Option<f64>>,
    /// The Animation pane is open on the right.
    pub animation_pane: Signal<bool>,
    /// Blocks copied with Copy or Cut, pasted with Paste.
    pub clipboard: Signal<Vec<Block>>,
    /// The slide a slide show starts from; `None` is the beginning.
    pub preview_from: Signal<Option<Id>>,
    /// Story View covers the editor while open.
    pub story: Signal<bool>,
    /// The Layers panel beside the canvas.
    pub layers_pane: Signal<bool>,
    /// The timeline's height in px, set by dragging the handle above it.
    pub timeline_height: Signal<f64>,
    /// Layers painted on the canvas besides the one being edited (which is
    /// `Doc::active_layer`). A view setting, not saved.
    pub layer_eyes: Signal<BTreeSet<Id>>,
    /// The slide whose Slide Properties dialog is open.
    pub slide_props: Signal<Option<Id>>,
    /// The layer whose Layer Properties dialog is open.
    pub layer_props: Signal<Option<Id>>,
    /// Smart guides: snap to other blocks and the slide while dragging.
    pub snap_guides: Signal<bool>,
    /// Paint the grid on the canvas, and snap drags to it.
    pub grid_show: Signal<bool>,
    pub grid_snap: Signal<bool>,
    /// Grid spacing, in stage pixels.
    pub grid_size: Signal<u32>,
    /// A block shown on the canvas in one of its states (chosen in the
    /// States section), whatever state it is really in. A view setting.
    pub state_preview: Signal<Option<(Id, String)>>,
    /// The Voiceover window is open, for the current slide.
    pub voiceover: Signal<bool>,
    /// The Review pane on the right: comments and review links.
    pub review_pane: Signal<bool>,
    /// The Change design gallery is open, for the slide on screen.
    pub design_gallery: Signal<bool>,
    /// The dialog that gathers quiz slides into a question pool.
    pub pool_dialog: Signal<bool>,
    /// The canvas shows the slide as a phone held upright lays it out.
    pub phone_view: Signal<bool>,
    /// The Classic ribbon's open tab (see `ribbon/commands.rs`).
    pub ribbon_tab: Signal<TabId>,
    /// The Classic ribbon is folded away, leaving only the tab names.
    pub ribbon_collapsed: Signal<bool>,
    /// The File page to open the backstage on: "info", "export", ...
    pub backstage_page: Signal<&'static str>,
}

/// Grid spacings offered in the More menu, in stage pixels.
pub const GRID_SIZES: [u32; 4] = [10, 20, 40, 80];

impl Ui {
    pub fn new() -> Self {
        let docked = crate::skin::store::layout() == crate::skin::Layout::Ribbon;
        Self {
            popped: Signal::new(BTreeSet::new()),
            panel: Signal::new(None),
            backstage: Signal::new(false),
            // In the Classic layout these are the docked panel's sections,
            // open from the start.
            format_pane: Signal::new(docked),
            triggers_pane: Signal::new(docked),
            trigger_editor: Signal::new(None),
            variables_dialog: Signal::new(false),
            about_dialog: Signal::new(false),
            google_fonts: Signal::new(false),
            notes: Signal::new(true),
            timeline: Signal::new(false),
            zoom: Signal::new(Zoom::Fit),
            painted_zoom: Signal::new(1.0),
            playhead: Signal::new(None),
            playing: Signal::new(false),
            play_until: Signal::new(None),
            animation_pane: Signal::new(false),
            clipboard: Signal::new(Vec::new()),
            preview_from: Signal::new(None),
            story: Signal::new(false),
            layers_pane: Signal::new(false),
            timeline_height: Signal::new(220.0),
            layer_eyes: Signal::new(BTreeSet::new()),
            slide_props: Signal::new(None),
            layer_props: Signal::new(None),
            snap_guides: Signal::new(true),
            grid_show: Signal::new(false),
            grid_snap: Signal::new(false),
            grid_size: Signal::new(GRID_SIZES[1]),
            state_preview: Signal::new(None),
            voiceover: Signal::new(false),
            review_pane: Signal::new(false),
            design_gallery: Signal::new(false),
            pool_dialog: Signal::new(false),
            phone_view: Signal::new(false),
            ribbon_tab: Signal::new(TabId::Home),
            ribbon_collapsed: Signal::new(false),
            backstage_page: Signal::new("info"),
        }
    }

    /// Open `panel`, or close it if it is the one open.
    pub fn toggle_panel(mut self, panel: Panel) {
        let open = *self.panel.peek() == Some(panel);
        self.panel.set((!open).then_some(panel));
    }

    /// Stop showing the slide at a moment; back to every block at rest.
    pub fn stop_scrubbing(mut self) {
        self.playing.set(false);
        self.play_until.set(None);
        self.playhead.set(None);
    }

    /// Step the zoom one notch in or out from what is painted now.
    pub fn step_zoom(mut self, inward: bool) {
        let now = (*self.painted_zoom.peek() * 100.0).round() as u32;
        let next = if inward {
            ZOOM_STEPS.iter().copied().find(|&z| z > now).unwrap_or(*ZOOM_STEPS.last().unwrap())
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|&z| z < now).unwrap_or(ZOOM_STEPS[0])
        };
        self.zoom.set(Zoom::Percent(next));
    }
}
