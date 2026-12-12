//! Player chrome, slides, layers and scenes.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::a11y::A11yConfig;
use super::blocks::{validate_block_list, Block};
use super::interactions::{FreeformInteraction, Question, ScreenRecording, SlideCompletionRule, Timeline, Trigger, TtsConfig};
use super::primitives::{d, Background, BreakpointId, Easing, LocalizedString};
use super::styling::BackgroundStack;
use crate::limits::*;
use crate::types::{Color, Id, LocaleKey, MediaSrc};
use crate::validate::{Validate, Validator};

// ---------------------------------------------------------------------------
// Player chrome
// ---------------------------------------------------------------------------

/// A CSS font-family stack: quoted names or identifier words, comma
/// separated. No `;`, braces or backslashes, so it is safe inside `::cue`.
static FONT_STACK_RX: LazyLock<regex::Regex> = LazyLock::new(|| {
    let entry = r#"(?:"[^"\\}<>;]+"|'[^'\\}<>;]+'|[A-Za-z][A-Za-z0-9\- ]*[A-Za-z0-9])"#;
    regex::Regex::new(&format!(r"^\s*{entry}\s*(?:,\s*{entry}\s*)*$")).unwrap()
});

pub fn is_font_stack(s: &str) -> bool {
    FONT_STACK_RX.is_match(s)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CaptionPosition {
    #[default]
    Bottom,
    Top,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct CaptionStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    pub font_size_px: u32,
    pub color: Color,
    pub background_color: Color,
    pub background_opacity: f64,
    pub position: CaptionPosition,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size_px: 16,
            color: Color::hex("#ffffff"),
            background_color: Color::hex("#000000"),
            background_opacity: 0.75,
            position: CaptionPosition::Bottom,
        }
    }
}

impl Validate for CaptionStyle {
    fn validate(&self, v: &mut Validator) {
        if let Some(f) = &self.font_family {
            v.max_len("fontFamily", f, MAX_NAME);
            if !is_font_stack(f) {
                v.error("fontFamily", "must be a CSS font-family list");
            }
        }
        v.range("fontSizePx", self.font_size_px.into(), 10.0, 72.0);
        v.range("backgroundOpacity", self.background_opacity, 0.0, 1.0);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Any,
    Landscape,
    Portrait,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ResourceType {
    #[default]
    Link,
    File,
    Video,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub id: Id,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<MediaSrc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<Id>,
    #[serde(default, rename = "type")]
    pub kind: ResourceType,
}

impl Validate for Resource {
    fn validate(&self, v: &mut Validator) {
        v.len_between("title", &self.title, 1, MAX_NAME);
        if self.url.is_none() && self.asset_id.is_none() {
            v.error("url", "a resource needs a url or an assetId");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GlossaryEntry {
    pub term: String,
    pub definition: String,
}

impl Validate for GlossaryEntry {
    fn validate(&self, v: &mut Validator) {
        v.len_between("term", &self.term, 1, MAX_NAME);
        v.max_len("definition", &self.definition, MAX_TEXT);
    }
}

/// The chrome around every slide.
///
/// As of schema 1.0.0 the player reads none of them; they are stored and
/// edited only, and each needs its behaviour defined when it is implemented.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerConfig {
    /// Mirrors Storyline's "modern" versus "classic" player style. The
    /// toggle exists but nothing reads it, and SCORMCraft has one player style,
    /// so it means nothing yet; kept so saved courses round-trip.
    pub modern_player: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub player_background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_photo: Option<MediaSrc>,
    pub show_seekbar: bool,
    pub show_sidebar: bool,
    pub show_resources: bool,
    pub show_glossary: bool,
    pub show_notes: bool,
    pub show_volume: bool,
    pub show_playback_speed: bool,
    pub show_captions: bool,
    pub show_replay: bool,
    /// Off by default: most LMSs provide their own close control.
    pub show_exit_course: bool,
    pub caption_style: CaptionStyle,
    pub mobile_orientation: Orientation,
    pub touch_gestures: bool,
    pub autoplay: bool,
    pub resources: Vec<Resource>,
    pub glossary: Vec<GlossaryEntry>,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            modern_player: true,
            player_background: None,
            cover_photo: None,
            show_seekbar: true,
            show_sidebar: true,
            show_resources: false,
            show_glossary: false,
            show_notes: false,
            show_volume: true,
            show_playback_speed: true,
            show_captions: true,
            show_replay: false,
            show_exit_course: false,
            caption_style: CaptionStyle::default(),
            mobile_orientation: Orientation::Any,
            touch_gestures: true,
            autoplay: false,
            resources: Vec::new(),
            glossary: Vec::new(),
        }
    }
}

impl Validate for PlayerConfig {
    fn validate(&self, v: &mut Validator) {
        v.nested("captionStyle", &self.caption_style);
        v.each("resources", &self.resources, 100);
        v.each("glossary", &self.glossary, MAX_ITEMS);
    }
}

// ---------------------------------------------------------------------------
// Slides
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TransitionType {
    None,
    Fade,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    Zoom,
    ZoomOut,
    Flip,
    Rotate,
    Cube,
    Cover,
    Uncover,
    Push,
    Morph,
    Dissolve,
}

fn default_transition_ms() -> f64 {
    300.0
}

fn ease() -> Easing {
    Easing::Ease
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SlideTransition {
    #[serde(rename = "type")]
    pub kind: TransitionType,
    /// Milliseconds.
    #[serde(default = "default_transition_ms")]
    pub duration: f64,
    #[serde(default = "ease")]
    pub easing: Easing,
}

impl Validate for SlideTransition {
    fn validate(&self, v: &mut Validator) {
        v.positive("duration", self.duration);
        v.range("duration", self.duration, 0.0, 10_000.0);
    }
}

/// What a layer does when the learner returns to its slide: `reset` starts
/// from the authored `visible` flag again, `resume` comes back shown or
/// hidden as it was when they left (and its blocks keep their states).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LayerRevisit {
    #[default]
    Reset,
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

/// An overlay on a slide, shown and hidden by triggers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SlideLayer {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub visible: bool,
    /// Modal overlay that dims the slide.
    #[serde(default)]
    pub is_dialog: bool,
    #[serde(default)]
    pub prevent_base_interaction: bool,
    /// Hide the base slide's blocks while visible.
    #[serde(default)]
    pub hide_base_objects: bool,
    /// Hide every other layer while visible.
    #[serde(default)]
    pub hide_other_layers: bool,
    #[serde(default)]
    pub hide_on_timeline_end: bool,
    #[serde(default)]
    pub pause_base_timeline: bool,
    #[serde(default)]
    pub revisit_behavior: LayerRevisit,
    /// Partial-canvas layers: percentage of the slide, pinned at `anchor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Timeline>,
}

impl Validate for SlideLayer {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        validate_block_list(v, "blocks", &self.blocks);
        v.opt_range("widthPct", self.width_pct, 1.0, 100.0);
        v.opt_range("heightPct", self.height_pct, 1.0, 100.0);
        v.nested("timeline", &self.timeline);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AdvanceBehavior {
    /// Wait for the learner to click Next.
    #[default]
    User,
    /// Advance `advanceDelayMs` after the timeline ends.
    Auto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SlideRevisit {
    Reset,
    Resume,
    /// Reset content slides, resume quiz and results slides.
    #[default]
    Auto,
}

/// Per-slide navigation overrides; absent fields fall back to the course.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SlideNavigation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_back: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_skip: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_next: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_prev: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_submit: Option<bool>,
}

/// Longest voiceover, in ms (an hour).
pub const MAX_AUDIO_MS: f64 = 3_600_000.0;

/// A slide's voiceover: a recording per language, its subtitles, and, when
/// it was generated rather than recorded, how.
fn is_zero_ms(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SlideAudio {
    pub src: BTreeMap<LocaleKey, MediaSrc>,
    #[serde(default = "d::t")]
    pub autoplay: bool,
    /// When on the slide's timeline the voiceover begins, in ms.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub start_ms: f64,
    /// Length of the recording, in ms. The slide lasts at least this long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    /// Subtitles per language, in time order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub captions: BTreeMap<LocaleKey, Vec<CaptionCue>>,
    /// Per language, the script and voice a generated recording was made from.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub generated: BTreeMap<LocaleKey, GeneratedVoice>,
}

impl SlideAudio {
    pub fn new(src: BTreeMap<LocaleKey, MediaSrc>) -> Self {
        SlideAudio { src, autoplay: true, start_ms: 0.0, duration_ms: None, captions: BTreeMap::new(), generated: BTreeMap::new() }
    }

    /// The subtitle showing at `ms` into the recording, in `locale`.
    pub fn caption_at(&self, locale: &LocaleKey, ms: f64) -> Option<&CaptionCue> {
        self.captions.get(locale)?.iter().find(|c| c.start <= ms && ms < c.end)
    }
}

impl Validate for SlideAudio {
    fn validate(&self, v: &mut Validator) {
        v.count("src", self.src.len(), 0, MAX_LOCALES);
        v.opt_range("durationMs", self.duration_ms, 0.0, MAX_AUDIO_MS);
        v.count("captions", self.captions.len(), 0, MAX_LOCALES);
        for (locale, cues) in &self.captions {
            v.at("captions", |v| v.each(locale.as_ref(), cues, MAX_CAPTIONS));
        }
        v.count("generated", self.generated.len(), 0, MAX_LOCALES);
        for (locale, g) in &self.generated {
            v.at("generated", |v| v.nested(locale.as_ref(), g));
        }
    }
}

/// Most subtitles per language on one slide.
pub const MAX_CAPTIONS: usize = 2_000;

/// One subtitle: `text` shows from `start` to `end`, in ms into the recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CaptionCue {
    pub id: Id,
    pub start: f64,
    pub end: f64,
    pub text: String,
}

impl Validate for CaptionCue {
    fn validate(&self, v: &mut Validator) {
        v.range("start", self.start, 0.0, MAX_AUDIO_MS);
        v.range("end", self.end, 0.0, MAX_AUDIO_MS);
        if self.end <= self.start {
            v.error("end", "must be after start");
        }
        v.len_between("text", &self.text, 1, MAX_TEXT);
    }
}

/// How a recording was generated: the speech engine, its voice and speed,
/// and the script it read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GeneratedVoice {
    /// The engine, e.g. `kokoro`; printable ASCII.
    pub engine: String,
    /// The engine's voice name, e.g. `af_heart`; printable ASCII.
    pub voice: String,
    #[serde(default = "d::one")]
    pub speed: f64,
    pub text: String,
}

impl Validate for GeneratedVoice {
    fn validate(&self, v: &mut Validator) {
        for (field, s) in [("engine", &self.engine), ("voice", &self.voice)] {
            v.len_between(field, s, 1, MAX_NAME);
            if !s.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                v.error(field, "must be printable ASCII");
            }
        }
        v.range("speed", self.speed, 0.5, 2.0);
        v.len_between("text", &self.text, 1, MAX_CONTENT);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SlideOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Background>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_stack: Option<BackgroundStack>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<SlideTransition>,
}

/// Author-placed alignment guides (editor only).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Guides {
    pub vertical: Vec<i32>,
    pub horizontal: Vec<i32>,
}

impl Validate for Guides {
    fn validate(&self, v: &mut Validator) {
        v.count("vertical", self.vertical.len(), 0, 50);
        v.count("horizontal", self.horizontal.len(), 0, 50);
        for g in self.vertical.iter().chain(&self.horizontal) {
            if g.abs() > 32_768 {
                v.error("", "guide positions must be within ±32768");
            }
        }
    }
}

/// How the slide root lays out its blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    #[default]
    Free,
    Grid,
    /// The slide holds one template-instance block laid out by its template.
    Template,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct GridConfig {
    pub cols: u32,
    pub gutter: f64,
    pub padding: f64,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self { cols: 12, gutter: 16.0, padding: 0.0 }
    }
}

impl Validate for GridConfig {
    fn validate(&self, v: &mut Validator) {
        v.range("cols", self.cols.into(), 1.0, 24.0);
        v.range("gutter", self.gutter, 0.0, 200.0);
        v.range("padding", self.padding, 0.0, 500.0);
    }
}

/// Per-breakpoint vertical scrolling; absent = no scroll.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SlideScroll {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop: Option<bool>,
    #[serde(rename = "tablet-landscape", skip_serializing_if = "Option::is_none")]
    pub tablet_landscape: Option<bool>,
    #[serde(rename = "tablet-portrait", skip_serializing_if = "Option::is_none")]
    pub tablet_portrait: Option<bool>,
    #[serde(rename = "phone-landscape", skip_serializing_if = "Option::is_none")]
    pub phone_landscape: Option<bool>,
    #[serde(rename = "phone-portrait", skip_serializing_if = "Option::is_none")]
    pub phone_portrait: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SlideBase {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Background>,
    /// Preferred over `background` when both are set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_stack: Option<BackgroundStack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<SlideTransition>,
    #[serde(default)]
    pub layers: Vec<SlideLayer>,
    #[serde(default)]
    pub advance_behavior: AdvanceBehavior,
    #[serde(default)]
    pub advance_delay_ms: u64,
    #[serde(default)]
    pub revisit_behavior: SlideRevisit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigation: Option<SlideNavigation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<SlideAudio>,
    /// Milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Timeline>,
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_rule: Option<SlideCompletionRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y: Option<A11yConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_master_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_recording: Option<ScreenRecording>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<TtsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeform_interaction: Option<FreeformInteraction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<BTreeMap<BreakpointId, SlideOverride>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guides: Option<Guides>,
    /// Hidden slides still play when reached, but aren't listed in the menu.
    #[serde(default = "d::t")]
    pub show_in_menu: bool,
    #[serde(default)]
    pub layout_mode: LayoutMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll: Option<SlideScroll>,
    /// Canvas height when scrolling is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_config: Option<GridConfig>,
}

impl Validate for SlideBase {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.opt_max_len("notes", &self.notes, MAX_TEXT);
        validate_block_list(v, "blocks", &self.blocks);
        let mut total = 0usize;
        for b in self.blocks.iter().chain(self.layers.iter().flat_map(|l| &l.blocks)) {
            b.walk(&mut |_| total += 1);
        }
        if total > MAX_SLIDE_BLOCKS {
            v.error("blocks", format!("a slide may hold at most {MAX_SLIDE_BLOCKS} objects, layers and groups included (got {total})"));
        }
        v.nested("background", &self.background);
        v.nested("backgroundStack", &self.background_stack);
        v.nested("transition", &self.transition);
        v.each("layers", &self.layers, 50);
        v.range("advanceDelayMs", self.advance_delay_ms as f64, 0.0, 3_600_000.0);
        if let Some(d) = self.duration {
            v.positive("duration", d);
            v.range("duration", d, 0.0, 3_600_000.0);
        }
        v.nested("audio", &self.audio);
        v.nested("timeline", &self.timeline);
        v.each("triggers", &self.triggers, 200);
        v.nested("completionRule", &self.completion_rule);
        v.nested("a11y", &self.a11y);
        v.nested("screenRecording", &self.screen_recording);
        v.nested("tts", &self.tts);
        v.nested("freeformInteraction", &self.freeform_interaction);
        if let Some(o) = &self.overrides {
            for ov in o.values() {
                v.nested("overrides", &ov.background_stack);
                v.nested("overrides", &ov.transition);
            }
        }
        v.nested("guides", &self.guides);
        if let Some(h) = self.scroll_height {
            v.range("scrollHeight", h.into(), 240.0, 16_000.0);
        }
        v.nested("gridConfig", &self.grid_config);
    }
}

fn eighty() -> f64 {
    80.0
}

fn three() -> u32 {
    3
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SlideKind {
    Content,
    Quiz {
        question: Question,
    },
    /// Draws questions from a course-level pool.
    QuizPool {
        #[serde(rename = "poolId")]
        pool_id: Id,
    },
    /// The score page. Pass/fail always uses the course's
    /// `scoring.passingScore`; this slide's own `passingScore` is stored but
    /// not read by the player. `maxRetries` limits the Retry button here and
    /// is separate from `scoring.maxAttempts` and a question's `maxAttempts`.
    Results {
        #[serde(default = "d::t", rename = "showScore")]
        show_score: bool,
        #[serde(default = "d::t", rename = "showPassFail")]
        show_pass_fail: bool,
        #[serde(default = "eighty", rename = "passingScore")]
        passing_score: f64,
        #[serde(default = "d::t", rename = "retryAllowed")]
        retry_allowed: bool,
        #[serde(default = "three", rename = "maxRetries")]
        max_retries: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Slide {
    #[serde(flatten)]
    pub base: SlideBase,
    #[serde(flatten)]
    pub kind: SlideKind,
}

impl Slide {
    pub fn id(&self) -> &Id {
        &self.base.id
    }

    /// Every block on the slide and its layers, including nested children.
    pub fn all_blocks(&self) -> Vec<&Block> {
        let mut out = Vec::new();
        let tops = self.base.blocks.iter().chain(self.base.layers.iter().flat_map(|l| &l.blocks));
        for b in tops {
            b.walk(&mut |x| out.push(x));
        }
        out
    }
}

impl Validate for Slide {
    fn validate(&self, v: &mut Validator) {
        self.base.validate(v);
        match &self.kind {
            SlideKind::Quiz { question } => v.nested("question", question),
            SlideKind::Results { passing_score, max_retries, .. } => {
                v.range("passingScore", *passing_score, 0.0, 100.0);
                v.range("maxRetries", (*max_retries).into(), 0.0, 100.0);
            }
            SlideKind::Content | SlideKind::QuizPool { .. } => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

/// Storyboard card position in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StoryPosition {
    pub x: f64,
    pub y: f64,
}

/// An ordered group of slides, like a chapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Scene {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<LocalizedString>,
    pub slides: Vec<Slide>,
    /// Default transition for the scene's slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<SlideTransition>,
    /// Default background for slides that set none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Background>,
    /// Locked until the previous scene is complete.
    #[serde(default)]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<StoryPosition>,
}

impl Validate for Scene {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.nested("description", &self.description);
        v.count("slides", self.slides.len(), 1, MAX_ITEMS);
        v.each("slides", &self.slides, MAX_ITEMS);
        v.nested("transition", &self.transition);
        v.nested("background", &self.background);
        if let Some(p) = self.position {
            v.range("position/x", p.x, 0.0, 1_000_000.0);
            v.range("position/y", p.y, 0.0, 1_000_000.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "00000001-0000-4000-8000-000000000000";

    /// Slide audio written before subtitles existed reads and writes back
    /// unchanged.
    #[test]
    fn slide_audio_defaults_keep_old_documents() {
        let raw = json!({ "src": { "en": "media/a/vo.mp3" }, "autoplay": true });
        let a: SlideAudio = serde_json::from_value(raw.clone()).unwrap();
        assert!(a.captions.is_empty() && a.generated.is_empty() && a.duration_ms.is_none());
        assert_eq!(serde_json::to_value(&a).unwrap(), raw);
        assert!(a.check().is_ok());
    }

    #[test]
    fn slide_audio_subtitles_and_generated_voice() {
        let a: SlideAudio = serde_json::from_value(json!({
            "src": { "en": "media/a/vo.wav" },
            "durationMs": 4000.0,
            "captions": { "en": [
                { "id": ID, "start": 0.0, "end": 1500.0, "text": "Welcome." },
                { "id": ID, "start": 1500.0, "end": 4000.0, "text": "Let's begin." }
            ] },
            "generated": { "en": { "engine": "kokoro", "voice": "af_heart", "speed": 1.0, "text": "Welcome. Let's begin." } }
        }))
        .unwrap();
        assert!(a.check().is_ok());
        let en = LocaleKey::try_from("en").unwrap();
        assert_eq!(a.caption_at(&en, 1499.0).map(|c| c.text.as_str()), Some("Welcome."));
        assert_eq!(a.caption_at(&en, 1500.0).map(|c| c.text.as_str()), Some("Let's begin."));
        assert!(a.caption_at(&en, 4000.0).is_none());

        let mut bad = a.clone();
        bad.captions.get_mut(&en).unwrap()[0].end = 0.0;
        assert!(bad.check().is_err(), "a cue must end after it starts");
        let mut bad = a.clone();
        bad.captions.get_mut(&en).unwrap()[1].text.clear();
        assert!(bad.check().is_err(), "a cue needs text");
        let mut bad = a;
        bad.generated.get_mut(&en).unwrap().voice = "af\u{1}".into();
        assert!(bad.check().is_err(), "voice names are printable ASCII");
    }

    fn slide_of_blocks(groups: usize, per_group: usize) -> Slide {
        let child = |n: usize| json!({ "id": format!("00000002-0000-4000-8000-{n:012}"), "type": "shape", "shape": "rectangle",
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
        let blocks: Vec<_> = (0..groups)
            .map(|g| json!({ "id": format!("00000003-0000-4000-8000-{g:012}"), "type": "group",
                "children": (0..per_group).map(|n| child(g * 1000 + n)).collect::<Vec<_>>(),
                "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
            .collect();
        serde_json::from_value(json!({ "id": ID, "name": "s", "type": "content", "blocks": blocks })).unwrap()
    }

    #[test]
    fn a_slide_holds_a_bounded_number_of_blocks() {
        assert!(slide_of_blocks(10, 400).check().is_ok());
        let err = slide_of_blocks(20, 400).check().expect_err("8,020 objects is over the limit").to_string();
        assert!(err.contains("at most 5000 objects"), "{err}");
    }
}
