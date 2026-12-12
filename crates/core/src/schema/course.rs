//! The course document root: metadata, theme, navigation, scoring, and the
//! course-wide integrity checks.
//!
//! Tenancy and the asset library are not part of the document. They are
//! server records; a course refers to assets by path or id.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::a11y::A11yConfig;
use super::blocks::{
    Block, BlockKind, ButtonActionType, Character, Component, HotspotActionType, SlideMaster, BUILTIN_STATES,
};
use super::expand::{drop_instances, Expansion, Problem};
use super::interactions::{
    BranchingPath, CompletionConfig, QuestionPool, Trigger, TriggerAction, TriggerEvent, Variable,
};
use super::media::{validate_map, FontRegistry};
use super::player_layout::PlayerLayout;
use super::primitives::{FontWeight, LocalizedString};
use super::slides::{PlayerConfig, Scene, Slide, SlideKind};
use super::styling::{BackgroundStack, Fill, VerticalAlign};
use crate::limits::*;
use crate::types::{is_theme_color_key, now, Color, Id, LocaleKey, MediaSrc, Timestamp};
use crate::validate::{Validate, ValidationErrors, Validator};

/// Version of the course JSON format this build writes, as semver.
///
/// Bump the minor version for additive changes (new optional fields, new
/// enum values) and the major version for anything an older reader would
/// misread. Nothing reads it back yet: every stored document is 1.0.0, and
/// the first major bump needs an upgrade step that runs before decoding (see
/// `docs/decisions/0001-course-format-stability.md`).
pub const SCHEMA_VERSION: &str = "1.5.0";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ScoringMode {
    #[default]
    Graded,
    KnowledgeCheck,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct ScoringConfig {
    pub mode: ScoringMode,
    pub passing_score: f64,
    /// 0 = unlimited.
    pub max_attempts: u32,
    pub show_results: bool,
    /// Report each interaction to the LMS.
    pub track_interactions: bool,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            mode: ScoringMode::Graded,
            passing_score: 80.0,
            max_attempts: 1,
            show_results: true,
            track_interactions: true,
        }
    }
}

impl Validate for ScoringConfig {
    fn validate(&self, v: &mut Validator) {
        v.range("passingScore", self.passing_score, 0.0, 100.0);
        v.range("maxAttempts", self.max_attempts.into(), 0.0, 1000.0);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum NavigationMode {
    Free,
    #[default]
    Linear,
    Locked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct NavigationConfig {
    pub mode: NavigationMode,
    pub show_menu: bool,
    pub show_progress: bool,
    pub allow_back: bool,
    pub allow_skip: bool,
}

impl Default for NavigationConfig {
    fn default() -> Self {
        Self { mode: NavigationMode::Linear, show_menu: true, show_progress: true, allow_back: true, allow_skip: false }
    }
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

/// Named typography bundle; only the set fields are applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextStylePreset {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_align: Option<VerticalAlign>,
}

impl Validate for TextStylePreset {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.opt_max_len("fontFamily", &self.font_family, MAX_NAME);
        v.opt_range("fontSize", self.font_size, 6.0, 400.0);
        v.opt_range("lineHeight", self.line_height, 0.8, 3.0);
        v.opt_range("letterSpacing", self.letter_spacing, -20.0, 100.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ButtonStylePreset {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<f64>,
}

impl Validate for ButtonStylePreset {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.opt_max_len("fontFamily", &self.font_family, MAX_NAME);
        v.opt_range("fontSize", self.font_size, 6.0, 400.0);
        v.opt_range("cornerRadius", self.corner_radius, 0.0, 500.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct ThemeColors {
    pub primary: Color,
    pub secondary: Color,
    pub accent: Color,
    pub background: Color,
    pub surface: Color,
    pub text: Color,
    pub text_light: Color,
    pub success: Color,
    pub error: Color,
    pub warning: Color,
    /// Extra named colours (`tint`, `ink`, ...), each reachable from any
    /// colour in the course as `var(--pd-<name>)`. The ten fixed colours
    /// above are reachable the same way (`var(--pd-primary)`,
    /// `var(--pd-text-light)`, ...); a palette entry named like one of them
    /// takes precedence. Names are `[a-z][a-z0-9-]{0,31}`. A theme pack's
    /// colourway is merged in here.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub palette: BTreeMap<String, Color>,
}

/// Most named colours in a theme palette.
pub const MAX_PALETTE: usize = 64;

impl ThemeColors {
    /// The fixed colour roles with the name each is known by in
    /// `var(--pd-<name>)`.
    pub fn roles(&self) -> [(&'static str, &Color); 10] {
        [
            ("primary", &self.primary),
            ("secondary", &self.secondary),
            ("accent", &self.accent),
            ("background", &self.background),
            ("surface", &self.surface),
            ("text", &self.text),
            ("text-light", &self.text_light),
            ("success", &self.success),
            ("error", &self.error),
            ("warning", &self.warning),
        ]
    }

    /// Every colour a `var(--pd-<name>)` can name, roles first and palette
    /// after, so a palette entry replaces a role of the same name.
    pub fn vars(&self) -> Vec<(String, &Color)> {
        let mut out: Vec<(String, &Color)> = self.roles().into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        for (k, v) in &self.palette {
            match out.iter_mut().find(|(n, _)| n == k) {
                Some(slot) => slot.1 = v,
                None => out.push((k.clone(), v)),
            }
        }
        out
    }

    /// Merge a colourway's palette over this one. An entry named like a
    /// fixed role also sets that role, so everything that reads the role
    /// directly (the stage background, buttons) follows the colourway.
    pub fn apply_palette(&mut self, palette: &BTreeMap<String, Color>) {
        for (k, v) in palette {
            match k.as_str() {
                "primary" => self.primary = v.clone(),
                "secondary" => self.secondary = v.clone(),
                "accent" => self.accent = v.clone(),
                "background" => self.background = v.clone(),
                "surface" => self.surface = v.clone(),
                "text" => self.text = v.clone(),
                "text-light" => self.text_light = v.clone(),
                "success" => self.success = v.clone(),
                "error" => self.error = v.clone(),
                "warning" => self.warning = v.clone(),
                _ => {}
            }
            self.palette.insert(k.clone(), v.clone());
        }
    }
}

impl Validate for ThemeColors {
    fn validate(&self, v: &mut Validator) {
        v.count("palette", self.palette.len(), 0, MAX_PALETTE);
        for k in self.palette.keys() {
            if !is_theme_color_key(k) {
                v.error("palette", format!("\"{k}\" is not a colour name ([a-z][a-z0-9-]{{0,31}})"));
            }
        }
    }
}

impl Default for ThemeColors {
    fn default() -> Self {
        let c = Color::hex;
        Self {
            primary: c("#0066cc"),
            secondary: c("#4d4d4d"),
            accent: c("#ff6600"),
            background: c("#ffffff"),
            surface: c("#f5f5f5"),
            text: c("#333333"),
            text_light: c("#666666"),
            success: c("#28a745"),
            error: c("#dc3545"),
            warning: c("#ffc107"),
            palette: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ThemeFonts {
    pub heading: String,
    pub body: String,
}

impl Default for ThemeFonts {
    fn default() -> Self {
        Self { heading: "Inter".into(), body: "Inter".into() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerChrome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_bar: Option<Color>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DecorationPosition {
    TopRight,
    BottomLeft,
    Watermark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QuestionDecoration {
    pub src: MediaSrc,
    pub position: DecorationPosition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_pct: Option<f64>,
}

/// Branded chrome for question slides. Gradients are typed [`Fill`]s
/// rather than free CSS strings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct QuestionChrome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_fill: Option<Fill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_radius: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_border_color: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_selected_fill: Option<Fill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submit_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decoration: Option<QuestionDecoration>,
}

impl Validate for QuestionChrome {
    fn validate(&self, v: &mut Validator) {
        v.nested("headerFill", &self.header_fill);
        v.opt_range("headerHeight", self.header_height, 0.0, 200.0);
        v.opt_range("optionRadius", self.option_radius, 0.0, 64.0);
        v.nested("optionSelectedFill", &self.option_selected_fill);
        v.opt_max_len("submitLabel", &self.submit_label, 40);
        if let Some(d) = &self.decoration {
            v.opt_range("decoration/opacity", d.opacity, 0.0, 1.0);
            v.opt_range("decoration/widthPct", d.width_pct, 1.0, 100.0);
        }
    }
}

/// Which theme pack a course's theme came from, and the colourway of it in
/// use. The theme itself is a copy: the course keeps working if the pack is
/// later replaced or deleted. This is the link back, for the studio to offer
/// the pack's slide templates and colourways.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ThemePackRef {
    /// The pack's id: `[a-z0-9-]{1,64}`.
    pub id: String,
    /// The pack version the theme was copied from.
    pub version: String,
    /// The colourway applied to `colors.palette`, if one is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colorway: Option<String>,
}

/// Whether `s` is a theme pack or colourway id: `[a-z0-9-]{1,64}`.
pub fn is_pack_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Validate for ThemePackRef {
    fn validate(&self, v: &mut Validator) {
        if !is_pack_id(&self.id) {
            v.error("id", "must be 1-64 lowercase letters, digits or hyphens");
        }
        v.len_between("version", &self.version, 1, 32);
        if let Some(c) = &self.colorway {
            if !is_pack_id(c) {
                v.error("colorway", "must be 1-64 lowercase letters, digits or hyphens");
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub colors: ThemeColors,
    #[serde(default)]
    pub fonts: ThemeFonts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<MediaSrc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_chrome: Option<PlayerChrome>,
    /// Inherited by every slide; slides choose to replace or layer over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_stack: Option<BackgroundStack>,
    #[serde(default)]
    pub text_styles: Vec<TextStylePreset>,
    #[serde(default)]
    pub button_styles: Vec<ButtonStylePreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_chrome: Option<QuestionChrome>,
    /// The theme pack this theme was applied from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<ThemePackRef>,
    /// The learner player's layout and look. Without it the player uses the
    /// `panels` preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<PlayerLayout>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            id: "default".into(),
            name: "Default".into(),
            colors: ThemeColors::default(),
            fonts: ThemeFonts::default(),
            logo: None,
            player_chrome: None,
            background_stack: None,
            text_styles: Vec::new(),
            button_styles: Vec::new(),
            question_chrome: None,
            pack: None,
            player: None,
        }
    }
}

impl Validate for Theme {
    fn validate(&self, v: &mut Validator) {
        v.nested("colors", &self.colors);
        v.nested("pack", &self.pack);
        v.max_len("id", &self.id, MAX_NAME);
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.max_len("fonts/heading", &self.fonts.heading, MAX_NAME);
        v.max_len("fonts/body", &self.fonts.body, MAX_NAME);
        v.nested("backgroundStack", &self.background_stack);
        v.each("textStyles", &self.text_styles, MAX_ITEMS);
        v.unique_by("textStyles", &self.text_styles, |p| p.id.clone(), "text style id");
        v.each("buttonStyles", &self.button_styles, MAX_ITEMS);
        v.unique_by("buttonStyles", &self.button_styles, |p| p.id.clone(), "button style id");
        v.nested("questionChrome", &self.question_chrome);
        v.nested("player", &self.player);
    }
}

// ---------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------

fn en() -> LocaleKey {
    LocaleKey::try_from("en").unwrap()
}

fn default_locales() -> Vec<LocaleKey> {
    vec![en()]
}

/// The author's own course version, which starts at 1.0.0. Unrelated to
/// [`SCHEMA_VERSION`] even though the two start out equal.
fn default_course_version() -> String {
    "1.0.0".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CourseMetadata {
    pub title: LocalizedString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<LocalizedString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    /// Author-facing course version, distinct from the schema version.
    #[serde(default = "default_course_version")]
    pub version: String,
    /// Primary locale and fallback for missing translations.
    #[serde(default = "en")]
    pub language: LocaleKey,
    #[serde(default = "default_locales")]
    pub supported_locales: Vec<LocaleKey>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<MediaSrc>,
    /// Template this course was created from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloned_from_course_id: Option<Id>,
    /// Missing in a document means "now" at decode time, so decoding such a
    /// document twice gives two different courses. Writers always set it.
    #[serde(default = "now")]
    pub created_at: Timestamp,
    #[serde(default = "now")]
    pub updated_at: Timestamp,
}

impl Validate for CourseMetadata {
    fn validate(&self, v: &mut Validator) {
        v.nested("title", &self.title);
        if self.title.0.is_empty() {
            v.error("title", "needs at least one locale");
        }
        v.nested("description", &self.description);
        if let Some(a) = &self.author {
            v.len_between("author", a, 1, MAX_NAME);
        }
        if let Some(o) = &self.organization {
            v.len_between("organization", o, 1, MAX_NAME);
        }
        v.max_len("version", &self.version, 20);
        v.count("supportedLocales", self.supported_locales.len(), 1, MAX_LOCALES);
        if !self.supported_locales.contains(&self.language) {
            v.error("supportedLocales", format!("must include the primary language \"{}\"", self.language));
        }
        v.count("tags", self.tags.len(), 0, MAX_TAGS);
        for t in &self.tags {
            v.max_len("tags", t, 100);
        }
    }
}

/// Author-time canvas size, painted at the desktop breakpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StageSize {
    pub width: u32,
    pub height: u32,
}

impl Default for StageSize {
    fn default() -> Self {
        Self { width: 1280, height: 720 }
    }
}

impl Validate for StageSize {
    fn validate(&self, v: &mut Validator) {
        v.range("width", self.width.into(), 320.0, 7680.0);
        v.range("height", self.height.into(), 240.0, 4320.0);
    }
}

fn schema_version() -> String {
    SCHEMA_VERSION.into()
}

// ---------------------------------------------------------------------------
// Course
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Course {
    /// Format version the document was written in. A document without one
    /// is read as the current version, which is only right while there has
    /// never been a second version.
    #[serde(default = "schema_version")]
    pub schema_version: String,
    pub id: Id,
    pub metadata: CourseMetadata,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub stage_size: StageSize,
    #[serde(default)]
    pub navigation: NavigationConfig,
    #[serde(default)]
    pub scoring: ScoringConfig,
    #[serde(default)]
    pub question_pools: Vec<QuestionPool>,
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub fonts: FontRegistry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y: Option<A11yConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<CompletionConfig>,
    #[serde(default)]
    pub branching_paths: Vec<BranchingPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<PlayerConfig>,
    #[serde(default)]
    pub slide_masters: Vec<SlideMaster>,
    #[serde(default)]
    pub components: Vec<Component>,
    #[serde(default)]
    pub characters: Vec<Character>,
}

/// Most bytes a whole course cover may be.
pub const COVER_TOTAL_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Most bytes of variables, and of characters, a cover keeps.
const COVER_SIDE_MAX_BYTES: usize = 64 * 1024;

/// Most bytes of blocks a course cover keeps.
pub const COVER_MAX_BYTES: usize = 1024 * 1024;

/// Keep blocks from the front of `blocks` while they fit in [`COVER_MAX_BYTES`].
fn cap_blocks(blocks: &mut Vec<Block>) {
    let mut used = 0usize;
    let keep = blocks
        .iter()
        .take_while(|b| {
            used = used.saturating_add(serde_json::to_vec(b).map_or(usize::MAX, |v| v.len()));
            used <= COVER_MAX_BYTES
        })
        .count();
    blocks.truncate(keep);
}

/// The ids of the components and characters the blocks use.
fn cover_uses(blocks: &[Block], components: &mut HashSet<Id>, characters: &mut HashSet<Id>) {
    for top in blocks {
        top.walk(&mut |b| match &b.kind {
            BlockKind::ComponentInstance { component_id } => {
                components.insert(component_id.clone());
            }
            BlockKind::Character { character_id, .. } => {
                characters.insert(character_id.clone());
            }
            _ => {}
        });
    }
}

fn trim_cover(slide: &mut Slide) {
    let base = &mut slide.base;
    base.layers.clear();
    base.triggers.clear();
    base.notes = None;
    base.audio = None;
    base.screen_recording = None;
    cap_blocks(&mut base.blocks);
    // A card draws the slide's objects, not its question or pool, so the
    // slide is kept as plain content.
    slide.kind = SlideKind::Content;
}

impl Course {
    /// This course with `to` as its language: every text that exists only in
    /// the old language moves to the new one, and the metadata says `to`.
    /// Text already in more than one language is left as it is, so a
    /// translated course keeps its translations. `None` when the course
    /// couldn't be rewritten (it always can, in practice).
    pub fn with_language(&self, to: LocaleKey) -> Option<Course> {
        let from = self.metadata.language.as_str().to_owned();
        let to_str = to.as_str().to_owned();
        let mut json = serde_json::to_value(self).ok()?;
        fn walk(v: &mut serde_json::Value, from: &str, to: &str) {
            match v {
                serde_json::Value::Object(map) => {
                    // A text in one language: `{ "en": "Hello" }`.
                    let single = map.len() == 1 && map.get(from).is_some_and(serde_json::Value::is_string);
                    if single && from != to {
                        if let Some(text) = map.remove(from) {
                            map.insert(to.to_owned(), text);
                        }
                        return;
                    }
                    for child in map.values_mut() {
                        walk(child, from, to);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items {
                        walk(child, from, to);
                    }
                }
                _ => {}
            }
        }
        walk(&mut json, &from, &to_str);
        let mut course: Course = serde_json::from_value(json).ok()?;
        course.metadata.language = to.clone();
        let mut locales: Vec<LocaleKey> = course.metadata.supported_locales.iter().filter(|l| l.as_str() != from).cloned().collect();
        if !locales.contains(&to) {
            locales.insert(0, to);
        }
        course.metadata.supported_locales = locales;
        Some(course)
    }

    /// The course's xAPI activity id: what an xAPI package's `tincan.xml`
    /// declares, and what the player reports against when the LMS's launch
    /// doesn't name one.
    pub fn activity_id(&self) -> String {
        format!("urn:scormcraft:course:{}", self.id)
    }

    /// Parse JSON and run every structural and integrity check.
    pub fn from_json(json: &str) -> Result<Self, CourseError> {
        let de = &mut serde_json::Deserializer::from_str(json);
        let course: Course = serde_path_to_error::deserialize(de).map_err(CourseError::from_path)?;
        course.check()?;
        Ok(course)
    }

    /// Like [`Course::from_json`], from an already-parsed value.
    pub fn from_value(value: serde_json::Value) -> Result<Self, CourseError> {
        let course = Self::decode(value)?;
        course.check()?;
        Ok(course)
    }

    /// Decode without validating, for tools that repair a course before
    /// checking it. Anything stored or played must pass [`Validate::check`].
    pub fn decode(value: serde_json::Value) -> Result<Self, CourseError> {
        serde_path_to_error::deserialize(value).map_err(CourseError::from_path)
    }

    /// The course with only its first slide, in its scene: what a course card
    /// in the library draws. The theme, masters, stage size and the rest stay
    /// as they are, so the slide looks as it does in the course. The slide
    /// keeps what is drawn on it, without its layers, triggers and notes, and
    /// at most [`COVER_MAX_BYTES`] of blocks, as a content slide; its master and the components
    /// and characters it uses stay (each capped the same way), the rest of
    /// the course's masters, components and characters go, so a card's cost
    /// stays bounded.
    pub fn into_cover(mut self) -> Course {
        let mut slide_master = None;
        let first = self.scenes.iter().position(|s| !s.slides.is_empty());
        self.scenes = match first {
            Some(i) => {
                let mut scene = self.scenes.swap_remove(i);
                scene.slides.truncate(1);
                if let Some(slide) = scene.slides.first_mut() {
                    trim_cover(slide);
                    slide_master = slide.base.slide_master_id.clone();
                }
                vec![scene]
            }
            None => Vec::new(),
        };
        // Only what the slide draws stays: its master, the components and
        // characters it (and they) use, and what the slide itself names.
        self.slide_masters.retain(|m| slide_master.as_ref() == Some(&m.id));
        self.slide_masters.iter_mut().for_each(|m| cap_blocks(&mut m.blocks));
        self.question_pools.clear();
        self.branching_paths.clear();
        let (mut components, mut characters) = (HashSet::new(), HashSet::new());
        for slide in self.scenes.iter().flat_map(|s| &s.slides) {
            cover_uses(&slide.base.blocks, &mut components, &mut characters);
        }
        for m in &self.slide_masters {
            cover_uses(&m.blocks, &mut components, &mut characters);
        }
        // A component may use others: follow them, with the bytes of the
        // components kept bounded as a whole.
        let mut kept: Vec<Component> = Vec::new();
        let mut used = 0usize;
        let mut pending: Vec<Id> = components.iter().cloned().collect();
        let mut seen: HashSet<Id> = HashSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(i) = self.components.iter().position(|c| c.id == id) else { continue };
            let mut c = self.components.swap_remove(i);
            cap_blocks(&mut c.blocks);
            used = used.saturating_add(serde_json::to_vec(&c).map_or(usize::MAX, |v| v.len()));
            // A component the slide needs is kept even when it is the one
            // that passes the budget (each is capped itself); none after it.
            let over = used > COVER_MAX_BYTES;
            let (mut more, mut chars) = (HashSet::new(), HashSet::new());
            cover_uses(&c.blocks, &mut more, &mut chars);
            characters.extend(chars);
            pending.extend(more);
            kept.push(c);
            if over {
                break;
            }
        }
        self.components = kept;
        self.characters.retain(|c| characters.contains(&c.id));
        self.bound_cover()
    }

    /// The last step of a cover: nothing the card doesn't draw may stay, and
    /// the whole stays under [`COVER_TOTAL_MAX_BYTES`]. A cover that still
    /// doesn't fit has no slide, so the card shows the course's letter.
    fn bound_cover(mut self) -> Course {
        // A slide that expands past the budget is drawn without its instances.
        let ex = Expansion::of(&self);
        let master = self.scenes.first().and_then(|s| s.slides.first()).and_then(|s| s.base.slide_master_id.clone());
        let mut size = self.scenes.iter().flat_map(|s| &s.slides).map(|s| ex.blocks_size(&s.base.blocks)).sum::<u64>();
        size = size.saturating_add(self.slide_masters.iter().filter(|m| Some(&m.id) == master.as_ref()).map(|m| ex.blocks_size(&m.blocks)).sum::<u64>());
        if size > MAX_EXPANDED_BLOCKS as u64 || self.components.iter().any(|c| ex.problem(&c.id).is_some()) {
            for slide in self.scenes.iter_mut().flat_map(|s| &mut s.slides) {
                drop_instances(&mut slide.base.blocks);
            }
            for m in &mut self.slide_masters {
                drop_instances(&mut m.blocks);
            }
            self.components.clear();
        }
        // A card shows the slide: the title is for the letter, so a few
        // locales and a few hundred characters of it are plenty.
        let m = &mut self.metadata;
        let one = m.title.0.remove(&m.language).map(|t| (m.language.clone(), t)).or_else(|| m.title.0.pop_first());
        m.title.0.clear();
        m.title.0.extend(one.map(|(k, t)| (k, t.chars().take(MAX_NAME).collect())));
        m.description = None;
        m.tags.clear();
        m.supported_locales.truncate(1);
        m.author = None;
        m.organization = None;
        // Variables and characters stay while they are small.
        fn small<T: Serialize>(items: &mut Vec<T>) {
            let mut used = 0usize;
            items.retain(|i| {
                used = used.saturating_add(serde_json::to_vec(i).map_or(usize::MAX, |b| b.len()));
                used <= COVER_SIDE_MAX_BYTES
            });
        }
        small(&mut self.variables);
        small(&mut self.characters);
        if serde_json::to_vec(&self).map_or(usize::MAX, |b| b.len()) > COVER_TOTAL_MAX_BYTES {
            self.scenes.clear();
            self.slide_masters.clear();
            self.components.clear();
            self.characters.clear();
            self.variables.clear();
        }
        self
    }

    pub fn slides(&self) -> impl Iterator<Item = &Slide> {
        self.scenes.iter().flat_map(|s| &s.slides)
    }

    pub fn find_slide(&self, id: &Id) -> Option<&Slide> {
        self.slides().find(|s| s.id() == id)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CourseError {
    /// The JSON doesn't have the course's shape. `path` locates the value
    /// (dotted, e.g. `scenes[0].slides[2].blocks`), as deep as decoding got.
    #[error("malformed course JSON at {path}: {source}")]
    Json { path: String, source: serde_json::Error },
    #[error(transparent)]
    Invalid(#[from] ValidationErrors),
}

impl CourseError {
    fn from_path(e: serde_path_to_error::Error<serde_json::Error>) -> Self {
        let path = e.path().to_string();
        CourseError::Json { path, source: e.into_inner() }
    }
}

impl Validate for Course {
    fn validate(&self, v: &mut Validator) {
        if !self.schema_version.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            || self.schema_version.split('.').count() != 3
        {
            v.error("schemaVersion", "must be semver, e.g. 1.0.0");
        }
        v.nested("metadata", &self.metadata);
        v.nested("theme", &self.theme);
        v.nested("stageSize", &self.stage_size);
        v.nested("scoring", &self.scoring);
        v.each("questionPools", &self.question_pools, 100);
        v.count("scenes", self.scenes.len(), 1, 100);
        v.each("scenes", &self.scenes, 100);
        v.each("variables", &self.variables, MAX_ITEMS);
        validate_map(v, "fonts", &self.fonts);
        v.nested("a11y", &self.a11y);
        v.nested("completion", &self.completion);
        v.each("branchingPaths", &self.branching_paths, 50);
        v.nested("player", &self.player);
        v.each("slideMasters", &self.slide_masters, 50);
        v.each("components", &self.components, 200);
        v.each("characters", &self.characters, 200);
        check_integrity(self, v);
    }
}

/// Course-wide invariants: every id is unique, and every reference points
/// at something that exists.
fn check_integrity(c: &Course, v: &mut Validator) {
    check_unique_ids(c, v);
    let course = CourseIds::of(c);
    for (si, scene) in c.scenes.iter().enumerate() {
        for (li, slide) in scene.slides.iter().enumerate() {
            check_slide_refs(&format!("scenes/{si}/slides/{li}"), slide, &course, v);
        }
    }
    check_branching_paths(c, &course, v);
    check_expansion(c, v);
}

/// What the components, masters and slides draw once instances are expanded.
fn check_expansion(c: &Course, v: &mut Validator) {
    let ex = Expansion::of(c);
    for (i, comp) in c.components.iter().enumerate() {
        let at = format!("components/{i}");
        match ex.problem(&comp.id) {
            Some(Problem::Cycle) => v.error(
                &at,
                format!("component \"{}\" contains itself, directly or through other components, or uses one that does", comp.name),
            ),
            Some(Problem::TooDeep) => {
                v.error(&at, format!("component \"{}\": components may nest at most {MAX_COMPONENT_DEPTH} levels deep", comp.name))
            }
            Some(Problem::TooLarge) => v.error(
                &at,
                format!(
                    "component \"{}\" may draw at most {MAX_SLIDE_BLOCKS} objects, instances of other components included (got {})",
                    comp.name,
                    ex.size(&comp.id).unwrap_or(0)
                ),
            ),
            None => {}
        }
    }
    // Each master is sized once, however many slides use it. A slide names
    // the first master with its id, like the renderer.
    let mut master_sizes: HashMap<&Id, u64> = HashMap::with_capacity(c.slide_masters.len());
    for (i, m) in c.slide_masters.iter().enumerate() {
        let n = ex.blocks_size(&m.blocks);
        master_sizes.entry(&m.id).or_insert(n);
        if n > MAX_SLIDE_BLOCKS as u64 {
            v.error(
                &format!("slideMasters/{i}"),
                format!("slide master \"{}\" may draw at most {MAX_SLIDE_BLOCKS} objects, component instances included (got {n})", m.name),
            );
        }
    }
    let mut course_total = 0u64;
    for (si, scene) in c.scenes.iter().enumerate() {
        for (li, slide) in scene.slides.iter().enumerate() {
            let base = &slide.base;
            let mut n = ex.blocks_size(&base.blocks);
            for l in &base.layers {
                n = n.saturating_add(ex.blocks_size(&l.blocks));
            }
            if let Some(m) = base.slide_master_id.as_ref().and_then(|id| master_sizes.get(id)) {
                n = n.saturating_add(*m);
            }
            course_total = course_total.saturating_add(n);
            if n > MAX_EXPANDED_BLOCKS as u64 {
                v.error(
                    &format!("scenes/{si}/slides/{li}"),
                    format!(
                        "slide \"{}\" would draw {n} objects with its master and component instances expanded; at most {MAX_EXPANDED_BLOCKS} are allowed",
                        base.name
                    ),
                );
            }
        }
    }
    if course_total > MAX_COURSE_BLOCKS as u64 {
        v.error(
            "",
            format!("the course would draw {course_total} objects across its slides, masters and component instances included; at most {MAX_COURSE_BLOCKS} are allowed"),
        );
    }
}

/// Ids are unique across the whole document so any entity is addressable by
/// id alone.
fn check_unique_ids(c: &Course, v: &mut Validator) {
    let mut seen: HashMap<&Id, &'static str> = HashMap::new();
    for (id, kind) in all_ids(c) {
        if let Some(prev) = seen.insert(id, kind) {
            v.error("", format!("duplicate id \"{id}\" (used by a {prev} and a {kind})"));
        }
    }
}

/// Every id in the document, with what it names, in document order.
fn all_ids(c: &Course) -> Vec<(&Id, &'static str)> {
    let mut ids: Vec<(&Id, &'static str)> = Vec::new();
    for scene in &c.scenes {
        ids.push((&scene.id, "scene"));
        for slide in &scene.slides {
            ids.push((slide.id(), "slide"));
            ids.extend(slide.base.layers.iter().map(|l| (&l.id, "layer")));
            ids.extend(slide.all_blocks().into_iter().map(|b| (b.id(), "block")));
            if let SlideKind::Quiz { question } = &slide.kind {
                ids.push((&question.base.id, "question"));
            }
        }
    }
    // Answers are keyed by question id, so two questions sharing one would
    // share a learner's attempts and grade.
    ids.extend(c.question_pools.iter().flat_map(|p| &p.questions).map(|q| (&q.base.id, "question")));
    ids.extend(c.variables.iter().map(|x| (&x.id, "variable")));
    ids.extend(c.question_pools.iter().map(|x| (&x.id, "question pool")));
    ids.extend(c.components.iter().map(|x| (&x.id, "component")));
    ids
}

/// The course-level ids a slide may refer to.
struct CourseIds<'a> {
    scenes: HashSet<&'a Id>,
    slides: HashSet<&'a Id>,
    variables: HashSet<&'a Id>,
    pools: HashSet<&'a Id>,
    components: HashSet<&'a Id>,
    characters: HashSet<&'a Id>,
    masters: HashSet<&'a Id>,
}

impl<'a> CourseIds<'a> {
    fn of(c: &'a Course) -> Self {
        CourseIds {
            scenes: c.scenes.iter().map(|s| &s.id).collect(),
            slides: c.slides().map(|s| s.id()).collect(),
            variables: c.variables.iter().map(|x| &x.id).collect(),
            pools: c.question_pools.iter().map(|p| &p.id).collect(),
            components: c.components.iter().map(|x| &x.id).collect(),
            characters: c.characters.iter().map(|x| &x.id).collect(),
            masters: c.slide_masters.iter().map(|m| &m.id).collect(),
        }
    }
}

/// The ids local to one slide: its blocks (nested ones included), layers
/// and cue points.
struct SlideIds<'a> {
    blocks: HashMap<&'a Id, &'a Block>,
    layers: HashSet<&'a Id>,
    cues: HashSet<&'a Id>,
    paths: HashSet<&'a Id>,
}

impl<'a> SlideIds<'a> {
    fn of(slide: &'a Slide) -> Self {
        SlideIds {
            blocks: slide.all_blocks().into_iter().map(|b| (b.id(), b)).collect(),
            layers: slide.base.layers.iter().map(|l| &l.id).collect(),
            cues: slide
                .base
                .timeline
                .iter()
                .chain(slide.base.layers.iter().filter_map(|l| l.timeline.as_ref()))
                .flat_map(|t| &t.cue_points)
                .map(|c| &c.id)
                .collect(),
            paths: slide.all_blocks().into_iter().flat_map(|b| &b.base.motion_paths).map(|m| &m.id).collect(),
        }
    }
}

fn missing(v: &mut Validator, path: &str, what: &str, id: &Id) {
    v.error(path, format!("refers to unknown {what} \"{id}\""));
}

fn check_slide_refs(at: &str, slide: &Slide, course: &CourseIds, v: &mut Validator) {
    let local = SlideIds::of(slide);
    if let SlideKind::QuizPool { pool_id } = &slide.kind {
        if !course.pools.contains(pool_id) {
            missing(v, &format!("{at}/poolId"), "question pool", pool_id);
        }
    }
    if let Some(m) = &slide.base.slide_master_id {
        if !course.masters.contains(m) {
            missing(v, &format!("{at}/slideMasterId"), "slide master", m);
        }
    }
    if let Some(f) = &slide.base.freeform_interaction {
        for id in f.block_ids() {
            if !local.blocks.contains_key(id) {
                missing(v, &format!("{at}/freeformInteraction"), "block", id);
            }
        }
    }
    for t in slide.base.timeline.iter().flat_map(|t| &t.entries) {
        if !local.blocks.contains_key(&t.object_id) {
            missing(v, &format!("{at}/timeline"), "block", &t.object_id);
        }
    }
    for b in local.blocks.values() {
        check_block_refs(&format!("{at}/blocks"), b, course, &local, v);
    }
    for (ti, trig) in slide.base.triggers.iter().enumerate() {
        check_trigger_refs(&format!("{at}/triggers/{ti}"), trig, course, &local, v);
    }
}

/// Things a block points at: its component, character or bound variable, and
/// the slide or layer its button or hotspot action goes to. An action with
/// no target is left alone (it does nothing); one with a target must name
/// something that exists.
fn check_block_refs(at: &str, b: &Block, course: &CourseIds, local: &SlideIds, v: &mut Validator) {
    match &b.kind {
        BlockKind::Button { action: Some(a), .. } if a.kind == ButtonActionType::GoToSlide => {
            check_action_slide(at, a.target.as_deref(), course, v)
        }
        BlockKind::Hotspot { action: Some(a), .. } => match a.kind {
            HotspotActionType::GoToSlide => check_action_slide(at, a.target.as_deref(), course, v),
            HotspotActionType::ShowLayer => check_action_layer(at, a.target.as_deref(), local, v),
            HotspotActionType::ShowFeedback => {}
        },
        BlockKind::ComponentInstance { component_id } if !course.components.contains(component_id) => {
            missing(v, at, "component", component_id)
        }
        BlockKind::Character { character_id, .. } if !course.characters.contains(character_id) => {
            missing(v, at, "character", character_id)
        }
        BlockKind::Slider { variable_id: Some(id), .. } | BlockKind::Dial { variable_id: Some(id), .. }
            if !course.variables.contains(id) =>
        {
            missing(v, at, "variable", id)
        }
        _ => {}
    }
}

fn check_action_slide(at: &str, target: Option<&str>, course: &CourseIds, v: &mut Validator) {
    if let Some(t) = target.filter(|t| !course.slides.iter().any(|s| s.as_str() == *t)) {
        v.error(at, format!("refers to unknown slide \"{t}\""));
    }
}

fn check_action_layer(at: &str, target: Option<&str>, local: &SlideIds, v: &mut Validator) {
    if let Some(t) = target.filter(|t| !local.layers.iter().any(|l| l.as_str() == *t)) {
        v.error(at, format!("refers to unknown layer on this slide \"{t}\""));
    }
}

/// A trigger's event, conditions and actions. Every issue is reported at the
/// trigger's own path.
fn check_trigger_refs(at: &str, trig: &Trigger, course: &CourseIds, local: &SlideIds, v: &mut Validator) {
    check_event_refs(at, &trig.event, course, local, v);
    for cond in &trig.conditions {
        if !course.variables.contains(&cond.variable_id) {
            missing(v, at, "variable", &cond.variable_id);
        }
        if let Some(other) = cond.compare_variable_id.as_ref().filter(|o| !course.variables.contains(*o)) {
            missing(v, at, "variable", other);
        }
    }
    for cond in &trig.state_conditions {
        check_local_block(at, &cond.target_id, local, v);
    }
    for action in &trig.actions {
        check_action_refs(at, action, course, local, v);
    }
}

fn check_local_block(at: &str, id: &Id, local: &SlideIds, v: &mut Validator) {
    if !local.blocks.contains_key(id) {
        missing(v, at, "block on this slide", id);
    }
}

fn check_event_refs(at: &str, event: &TriggerEvent, course: &CourseIds, local: &SlideIds, v: &mut Validator) {
    match event {
        TriggerEvent::Click { target_id } | TriggerEvent::Hover { target_id } => {
            check_local_block(at, target_id, local, v)
        }
        TriggerEvent::MediaComplete { object_id } => check_local_block(at, object_id, local, v),
        TriggerEvent::MotionComplete { path_id } if !local.paths.contains(path_id) => {
            missing(v, at, "motion path on this slide", path_id)
        }
        TriggerEvent::DragDrop { source_id, target_id } => {
            check_local_block(at, source_id, local, v);
            check_local_block(at, target_id, local, v);
        }
        TriggerEvent::VariableChange { variable_id } if !course.variables.contains(variable_id) => {
            missing(v, at, "variable", variable_id)
        }
        TriggerEvent::StateChange { target_id, .. } => check_local_block(at, target_id, local, v),
        TriggerEvent::LayerStart { layer_id } if !local.layers.contains(layer_id) => {
            missing(v, at, "layer on this slide", layer_id)
        }
        TriggerEvent::TimelineReach { cue_point_id, layer_id, .. } => {
            if let Some(id) = cue_point_id.as_ref().filter(|id| !local.cues.contains(*id)) {
                missing(v, at, "cue point", id);
            }
            if let Some(id) = layer_id.as_ref().filter(|id| !local.layers.contains(*id)) {
                missing(v, at, "layer on this slide", id);
            }
        }
        _ => {}
    }
}

fn check_action_refs(at: &str, action: &TriggerAction, course: &CourseIds, local: &SlideIds, v: &mut Validator) {
    match action {
        TriggerAction::GoToSlide { slide_id } if !course.slides.contains(slide_id) => {
            missing(v, at, "slide", slide_id)
        }
        TriggerAction::OpenLightbox { slide_id } if !course.slides.contains(slide_id) => {
            missing(v, at, "slide", slide_id)
        }
        TriggerAction::GoToScene { scene_id } if !course.scenes.contains(scene_id) => {
            missing(v, at, "scene", scene_id)
        }
        TriggerAction::ShowLayer { layer_id }
        | TriggerAction::HideLayer { layer_id }
        | TriggerAction::ToggleLayer { layer_id }
            if !local.layers.contains(layer_id) =>
        {
            missing(v, at, "layer on this slide", layer_id)
        }
        TriggerAction::SetVariable { variable_id, .. } if !course.variables.contains(variable_id) => {
            missing(v, at, "variable", variable_id)
        }
        TriggerAction::MoveAlongPath { path_id } if !local.paths.contains(path_id) => {
            missing(v, at, "motion path on this slide", path_id)
        }
        TriggerAction::PlayMedia { object_id }
        | TriggerAction::PauseMedia { object_id }
        | TriggerAction::StopMedia { object_id }
        | TriggerAction::AddClass { target_id: object_id, .. } => check_local_block(at, object_id, local, v),
        TriggerAction::SetState { target_id, state } => match local.blocks.get(target_id) {
            None => missing(v, at, "block on this slide", target_id),
            Some(b) => {
                let known =
                    BUILTIN_STATES.contains(&state.as_str()) || b.base.states.iter().any(|s| &s.name == state);
                if !known {
                    v.error(at, format!("block \"{target_id}\" has no state \"{state}\""));
                }
            }
        },
        _ => {}
    }
}

fn check_branching_paths(c: &Course, course: &CourseIds, v: &mut Validator) {
    for (bi, path) in c.branching_paths.iter().enumerate() {
        let at = format!("branchingPaths/{bi}");
        for step in &path.steps {
            if !course.scenes.contains(&step.scene_id) {
                missing(v, &at, "scene", &step.scene_id);
            }
            if let Some(s) = &step.slide_id {
                if !course.slides.contains(s) {
                    missing(v, &at, "slide", s);
                }
            }
        }
    }
    if c.branching_paths.iter().filter(|p| p.is_default).count() > 1 {
        v.error("branchingPaths", "at most one path may be the default");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn minimal() -> serde_json::Value {
        json!({
            "id": id(1),
            "metadata": { "title": { "en": "Safety 101" } },
            "variables": [{ "id": id(50), "name": "score", "type": "number", "defaultValue": 0 }],
            "scenes": [{
                "id": id(2), "name": "Intro",
                "slides": [
                    {
                        "id": id(3), "name": "Welcome", "type": "content",
                        "blocks": [{ "id": id(4), "type": "button", "label": { "en": "Go" },
                            "position": { "x": 0, "y": 0 }, "size": { "width": 100, "height": 40 } }],
                        "layers": [{ "id": id(5), "name": "Popup" }],
                        "triggers": [{
                            "id": id(6), "event": { "type": "click", "targetId": id(4) },
                            "actions": [{ "type": "showLayer", "layerId": id(5) },
                                        { "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" }]
                        }]
                    },
                    { "id": id(7), "name": "Done", "type": "results" }
                ]
            }]
        })
    }

    #[test]
    fn changing_language_moves_single_language_text() {
        let mut v = minimal();
        // A text already in two languages stays as it is.
        v["scenes"][0]["slides"][0]["blocks"][0]["label"] = json!({ "en": "Go", "fr": "Allez" });
        let c: Course = serde_json::from_value(v).unwrap();
        let es = c.with_language(LocaleKey::try_from("es").unwrap()).unwrap();
        assert_eq!(es.metadata.language.as_str(), "es");
        assert_eq!(es.metadata.title.get("es"), Some("Safety 101"));
        assert_eq!(es.metadata.title.get("en"), None);
        assert_eq!(es.metadata.supported_locales.iter().map(|l| l.as_str()).collect::<Vec<_>>(), ["es"]);
        let back = serde_json::to_value(&es).unwrap();
        assert_eq!(back["scenes"][0]["slides"][0]["blocks"][0]["label"], json!({ "en": "Go", "fr": "Allez" }));
        // Names, ids and everything else are untouched.
        assert_eq!(es.scenes[0].name, "Intro");
        assert_eq!(es.id, c.id);
        es.check().unwrap();
        // And back again.
        let en = es.with_language(LocaleKey::try_from("en").unwrap()).unwrap();
        assert_eq!(serde_json::to_value(&en).unwrap(), serde_json::to_value(&c).unwrap());
    }

    #[test]
    fn theme_palette_and_pack_are_optional_and_round_trip() {
        // A theme written before palettes and packs existed reads and writes back unchanged.
        let old = json!({ "id": "default", "name": "Default" });
        let t: Theme = serde_json::from_value(old).unwrap();
        assert!(t.colors.palette.is_empty() && t.pack.is_none());
        let back = serde_json::to_value(&t).unwrap();
        assert!(back["colors"].get("palette").is_none() && back.get("pack").is_none(), "{back}");

        let t: Theme = serde_json::from_value(json!({
            "id": "t", "name": "T",
            "colors": { "palette": { "tint": "#fff1e6", "ink": "var(--pd-text)" } },
            "pack": { "id": "field-manual", "version": "1.0.0", "colorway": "housing" }
        }))
        .unwrap();
        t.check().unwrap();
        assert_eq!(t.pack.as_ref().and_then(|p| p.colorway.as_deref()), Some("housing"));
        assert_eq!(serde_json::to_value(&t).unwrap()["colors"]["palette"]["tint"], "#fff1e6");
    }

    #[test]
    fn theme_palette_and_pack_are_checked() {
        for key in ["Tint", "1a", "a_b", "", "has space"] {
            let t: Theme =
                serde_json::from_value(json!({ "id": "t", "name": "T", "colors": { "palette": { key: "#fff" } } })).unwrap();
            assert!(t.check().is_err(), "palette key {key:?}");
        }
        // A palette value is a Color, so it can't carry anything else.
        assert!(serde_json::from_value::<Theme>(json!({ "id": "t", "name": "T", "colors": { "palette": { "a": "var(--x)" } } })).is_err());
        for pack in [json!({ "id": "Bad", "version": "1" }), json!({ "id": "ok", "version": "" }), json!({ "id": "ok", "version": "1", "colorway": "A B" })] {
            let t: Theme = serde_json::from_value(json!({ "id": "t", "name": "T", "pack": pack })).unwrap();
            assert!(t.check().is_err(), "{pack}");
        }
        let many: BTreeMap<String, String> = (0..=MAX_PALETTE).map(|i| (format!("c{i}"), "#fff".into())).collect();
        let t: Theme = serde_json::from_value(json!({ "id": "t", "name": "T", "colors": { "palette": many } })).unwrap();
        assert!(t.check().is_err(), "too many palette colours");
    }

    #[test]
    fn colourway_palette_merges_over_the_roles_and_the_palette() {
        let mut colors = ThemeColors::default();
        colors.palette.insert("tint".into(), Color::hex("#111111"));
        let way: BTreeMap<String, Color> =
            [("accent".to_owned(), Color::hex("#f4a259")), ("tint".to_owned(), Color::hex("#fff1e6")), ("ink".to_owned(), Color::hex("#222222"))].into();
        colors.apply_palette(&way);
        assert_eq!(colors.accent, Color::hex("#f4a259"), "a role named in the palette follows it");
        assert_eq!(colors.palette["tint"], Color::hex("#fff1e6"));
        let vars: BTreeMap<String, String> = colors.vars().into_iter().map(|(k, v)| (k, v.to_string())).collect();
        assert_eq!(vars["accent"], "#f4a259");
        assert_eq!(vars["ink"], "#222222");
        assert_eq!(vars["text-light"], "#666666");
        assert_eq!(vars.len(), 12, "ten roles, plus tint and ink");
    }

    #[test]
    fn a_cover_is_the_first_slide_alone() {
        let mut v = minimal();
        v["scenes"].as_array_mut().unwrap().push(json!({ "id": id(90), "name": "More", "slides": [{ "id": id(91), "name": "Later", "type": "content" }] }));
        let c = Course::from_value(v).unwrap();
        let theme = c.theme.clone();
        let cover = c.into_cover();
        assert_eq!(cover.scenes.len(), 1);
        assert_eq!(cover.slides().map(|s| s.base.name.as_str()).collect::<Vec<_>>(), ["Welcome"]);
        assert_eq!(cover.theme, theme);
    }

    #[test]
    fn a_cover_is_bounded_however_heavy_the_first_slide_is() {
        let mut v = minimal();
        let text = "x".repeat(4_900);
        let blocks: Vec<_> = (0..400)
            .map(|n| {
                json!({ "id": id(1000 + n), "type": "text", "content": { "en": text },
                "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } })
            })
            .collect();
        v["scenes"][0]["slides"][0]["blocks"] = json!(blocks);
        v["scenes"][0]["slides"][0]["triggers"] = json!([{ "id": id(6), "event": { "type": "slideStart" },
            "actions": [{ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" }] }]);
        v["scenes"][0]["slides"][0]["layers"] = json!([]);
        let c = Course::from_value(v).unwrap();
        assert!(!c.slides().next().unwrap().base.triggers.is_empty());
        let cover = c.into_cover();
        let slide = cover.slides().next().unwrap();
        assert!(!slide.base.blocks.is_empty() && slide.base.blocks.len() < 400);
        assert!(slide.base.layers.is_empty() && slide.base.triggers.is_empty());
        assert!(serde_json::to_vec(&cover).unwrap().len() < COVER_MAX_BYTES + 64 * 1024);
    }

    #[test]
    fn a_cover_keeps_only_the_master_and_components_its_slide_uses() {
        let mut v = minimal();
        let text = "x".repeat(4_900);
        let heavy = |n: u32| {
            (0..200)
                .map(|k| json!({ "id": id(100_000 + n * 1000 + k), "type": "text", "content": { "en": text },
                    "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
                .collect::<Vec<_>>()
        };
        let masters: Vec<_> = (0..20).map(|n| json!({ "id": id(2000 + n), "name": format!("M{n}"), "blocks": heavy(n) })).collect();
        let comps: Vec<_> = (0..5).map(|n| json!({ "id": id(3000 + n), "name": format!("C{n}"), "blocks": heavy(30 + n) })).collect();
        v["slideMasters"] = json!(masters);
        v["components"] = json!(comps);
        v["scenes"][0]["slides"][0]["slideMasterId"] = json!(id(2003));
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        v["scenes"][0]["slides"][0]["blocks"] = json!([{ "id": id(900), "type": "component-instance", "componentId": id(3002),
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }]);
        let c = Course::from_value(v).unwrap();
        assert!(serde_json::to_vec(&c).unwrap().len() > 5_000_000);
        let cover = c.into_cover();
        assert_eq!(cover.slide_masters.iter().map(|m| m.id.to_string()).collect::<Vec<_>>(), [id(2003)]);
        assert_eq!(cover.components.iter().map(|m| m.id.to_string()).collect::<Vec<_>>(), [id(3002)]);
        assert!(serde_json::to_vec(&cover).unwrap().len() < 3 * COVER_MAX_BYTES);
    }

    #[test]
    fn a_cover_drops_a_first_slides_question_and_pool() {
        let big = "x".repeat(40_000);
        let choices: Vec<_> = (0..50).map(|n| json!({ "id": id(200 + n), "text": { "en": big }, "correct": n == 0 })).collect();
        let question = |n: u32| json!({ "id": id(n), "type": "multiple-choice", "prompt": { "en": big }, "choices": choices.clone() });
        let mut v = minimal();
        v["scenes"][0]["slides"][0] = json!({ "id": id(3), "name": "Q", "type": "quiz", "question": question(60) });
        let cover = Course::from_value(v.clone()).unwrap().into_cover();
        assert!(serde_json::to_vec(&cover).unwrap().len() < 64 * 1024);
        assert!(matches!(cover.slides().next().unwrap().kind, SlideKind::Content));

        v["scenes"][0]["slides"][0] = json!({ "id": id(3), "name": "P", "type": "quiz-pool", "poolId": id(74) });
        v["questionPools"] = json!([{ "id": id(74), "name": "P", "drawCount": 1, "questions": [question(61)] }]);
        let cover = Course::from_value(v).unwrap().into_cover();
        assert!(cover.question_pools.is_empty());
        assert!(serde_json::to_vec(&cover).unwrap().len() < 64 * 1024);
    }

    #[test]
    fn a_cover_keeps_a_component_that_passes_the_budget() {
        let text = "x".repeat(4_900);
        let heavy = |n: u32| {
            (0..300)
                .map(|k| json!({ "id": id(100_000 + n * 1000 + k), "type": "text", "content": { "en": text },
                    "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
                .collect::<Vec<_>>()
        };
        let mut v = minimal();
        v["components"] = json!([{ "id": id(3001), "name": "Big", "blocks": heavy(1) }]);
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        v["scenes"][0]["slides"][0]["blocks"] = json!([{ "id": id(900), "type": "component-instance", "componentId": id(3001),
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }]);
        let cover = Course::from_value(v).unwrap().into_cover();
        assert_eq!(cover.components.len(), 1, "the instance still has its component");
        assert!(serde_json::to_vec(&cover).unwrap().len() < 3 * COVER_MAX_BYTES);
    }

    // Components of `width`-wide levels: level 0 holds one text, each level
    // above holds `widths[level]` instances of the level below. Ids are
    // unique across all of them.
    fn nested_components(widths: &[u32]) -> serde_json::Value {
        let mut next = 500_000u32;
        let mut take = || {
            next += 1;
            next
        };
        let mut comps = vec![json!({ "id": id(3000), "name": "L0", "blocks": [{ "id": id(take()), "type": "text",
            "content": { "en": "x" }, "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }] })];
        for (n, w) in widths.iter().enumerate() {
            let below = id(3000 + n as u32);
            let blocks: Vec<_> = (0..*w)
                .map(|_| json!({ "id": id(take()), "type": "component-instance", "componentId": below,
                    "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
                .collect();
            comps.push(json!({ "id": id(3001 + n as u32), "name": format!("L{}", n + 1), "blocks": blocks }));
        }
        json!(comps)
    }

    fn with_instances(mut v: serde_json::Value, of: u32, count: u32) -> serde_json::Value {
        let blocks: Vec<_> = (0..count)
            .map(|k| json!({ "id": id(900_000 + k), "type": "component-instance", "componentId": id(of),
                "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
            .collect();
        v["scenes"][0]["slides"][0]["blocks"] = json!(blocks);
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        v
    }

    fn messages(v: serde_json::Value) -> Vec<String> {
        match Course::from_value(v) {
            Ok(_) => Vec::new(),
            Err(CourseError::Invalid(e)) => e.0.into_iter().map(|i| i.message).collect(),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn a_component_cannot_contain_itself() {
        let inst = |n: u32, of: u32| json!({ "id": id(n), "type": "component-instance", "componentId": id(of),
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
        let mut v = with_instances(minimal(), 3000, 1);
        v["components"] = json!([{ "id": id(3000), "name": "Loop", "blocks": [inst(700, 3000)] }]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("contains itself")), "{m:?}");

        let mut v = with_instances(minimal(), 3000, 1);
        v["components"] = json!([
            { "id": id(3000), "name": "A", "blocks": [inst(700, 3001)] },
            { "id": id(3001), "name": "B", "blocks": [inst(701, 3002)] },
            { "id": id(3002), "name": "C", "blocks": [inst(702, 3000)] },
        ]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("contains itself")), "{m:?}");
    }

    #[test]
    fn instances_that_fan_out_past_the_cap_are_refused() {
        let mut v = with_instances(minimal(), 3003, 50);
        v["components"] = nested_components(&[50, 50, 50]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("at most 5000 objects")), "{m:?}");

        // Two levels is under the component cap, but the slide's 50 of them is not.
        let mut v = with_instances(minimal(), 3002, 50);
        v["components"] = nested_components(&[50, 50]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("would draw") && m.contains("at most 10000")), "{m:?}");
    }

    #[test]
    fn components_nest_only_so_deep() {
        let mut v = with_instances(minimal(), 3005, 1);
        v["components"] = nested_components(&[1, 1, 1, 1, 1]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("levels deep")), "{m:?}");
        let mut v = with_instances(minimal(), 3003, 1);
        v["components"] = nested_components(&[1, 1, 1]);
        assert!(messages(v).is_empty());
    }

    fn text(n: u32) -> serde_json::Value {
        json!({ "id": id(n), "type": "text", "content": { "en": "x" }, "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } })
    }

    #[test]
    fn a_master_is_walked_once_however_many_slides_use_it() {
        use super::super::expand::VISITS;
        let mut v = minimal();
        v["slideMasters"] = json!([{ "id": id(2000), "name": "Big", "blocks": (0..450u32).map(|k| text(10_000 + k)).collect::<Vec<_>>() }]);
        let slides: Vec<_> = (0..120u32)
            .map(|k| json!({ "id": id(500_000 + k), "name": "S", "type": "content", "slideMasterId": id(2000) }))
            .collect();
        v["scenes"][0]["slides"] = json!(slides);
        let c = Course::decode(v).unwrap();
        VISITS.with(|n| n.set(0));
        c.check().unwrap();
        let visits = VISITS.with(|n| n.get());
        // The master once, plus a handful for everything else; 120 walks of
        // it would be 54,000.
        assert!(visits < 2 * 450 + 200, "{visits} blocks walked");
    }

    #[test]
    fn issues_are_capped_and_counted() {
        let mut v = minimal();
        let slides: Vec<_> = (0..300u32).map(|k| json!({ "id": id(500_000 + k), "name": "", "type": "content" })).collect();
        v["scenes"][0]["slides"] = json!(slides);
        let e = Course::decode(v).unwrap().check().unwrap_err();
        assert_eq!(e.0.len(), crate::validate::MAX_ISSUES + 1);
        assert!(e.0.last().unwrap().message.contains("more issue(s)"));
    }

    #[test]
    fn a_course_has_a_budget_of_drawn_objects() {
        // Two instances of a 4,500-object component is a 9,002-object slide,
        // which is fine alone; the course as a whole is not unbounded.
        let group = |g: u32| json!({ "id": id(10_000 + g), "type": "group", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 },
            "children": (0..499u32).map(|k| text(100_000 + g * 1000 + k)).collect::<Vec<_>>() });
        let course = |slides: u32| {
            let mut v = minimal();
            v["components"] = json!([{ "id": id(3000), "name": "Big", "blocks": (0..9).map(group).collect::<Vec<_>>() }]);
            let list: Vec<_> = (0..slides)
                .map(|k| json!({ "id": id(500_000 + k), "name": "S", "type": "content", "blocks": [
                    { "id": id(600_000 + 2 * k), "type": "component-instance", "componentId": id(3000), "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } },
                    { "id": id(600_001 + 2 * k), "type": "component-instance", "componentId": id(3000), "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } },
                ] }))
                .collect();
            v["scenes"][0]["slides"] = json!(list);
            v
        };
        assert!(messages(course(6)).is_empty());
        let m = messages(course(7));
        assert!(m.iter().any(|m| m.contains("the course would draw") && m.contains("at most 60000")), "{m:?}");
    }

    #[test]
    fn a_master_is_held_to_the_object_cap() {
        let blocks: Vec<_> = (0..11u32)
            .map(|g| json!({ "id": id(10_000 + g), "type": "group", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 },
                "children": (0..499u32).map(|k| json!({ "id": id(20_000 + g * 1000 + k), "type": "text", "content": { "en": "x" },
                    "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } })).collect::<Vec<_>>() }))
            .collect();
        let mut v = minimal();
        v["slideMasters"] = json!([{ "id": id(2000), "name": "Heavy", "blocks": blocks }]);
        let m = messages(v);
        assert!(m.iter().any(|m| m.contains("slide master") && m.contains("at most 5000")), "{m:?}");
    }

    #[test]
    fn ordinary_component_use_is_unaffected() {
        // 100 instances of a 10-object component, which another component also uses.
        let text = |n: u32| json!({ "id": id(n), "type": "text", "content": { "en": "x" },
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
        let mut v = with_instances(minimal(), 3001, 100);
        v["components"] = json!([
            { "id": id(3000), "name": "Ten", "blocks": (0..10).map(|k| text(800 + k)).collect::<Vec<_>>() },
            { "id": id(3001), "name": "Card", "blocks": [text(820), { "id": id(821), "type": "component-instance", "componentId": id(3000),
                "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }] },
        ]);
        Course::from_value(v).unwrap();
    }

    #[test]
    fn the_expansion_is_counted_without_recursion() {
        let mut v = with_instances(minimal(), 3000, 1);
        let inst = |n: u32, of: u32| json!({ "id": id(n), "type": "component-instance", "componentId": id(of),
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
        // A chain of 150 components, each using the next, and the last using the first.
        let comps: Vec<_> = (0..150u32).map(|n| json!({ "id": id(3000 + n), "name": format!("C{n}"),
            "blocks": [inst(700 + n, 3000 + (n + 1) % 150)] })).collect();
        v["components"] = json!(comps);
        let c = Course::decode(v).unwrap();
        let ex = Expansion::of(&c);
        assert_eq!(ex.problem(&c.components[0].id), Some(Problem::Cycle));
        assert_eq!(ex.blocks_size(&c.slides().next().unwrap().base.blocks), 1);
    }

    #[test]
    fn a_cover_never_draws_a_loop_or_a_fan_out() {
        let mut v = with_instances(minimal(), 3003, 50);
        v["components"] = nested_components(&[50, 50, 50]);
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        let cover = Course::decode(v).unwrap().into_cover();
        let ex = Expansion::of(&cover);
        let slide = cover.slides().next().unwrap();
        assert!(ex.blocks_size(&slide.base.blocks) <= MAX_EXPANDED_BLOCKS as u64);
    }

    #[test]
    fn a_cover_is_bounded_as_a_whole() {
        let mut v = minimal();
        let big: serde_json::Map<String, serde_json::Value> =
            (0..50u8).map(|n| (format!("{}{}", (b'a' + n / 10) as char, (b'a' + n % 10) as char), json!("t".repeat(5_000)))).collect();
        v["metadata"]["title"] = serde_json::Value::Object(big.clone());
        v["metadata"]["description"] = serde_json::Value::Object(big);
        v["variables"] = json!((0..400u32).map(|n| json!({ "id": id(60_000 + n), "name": format!("v{n}"), "type": "string",
            "defaultValue": "d".repeat(5_000) })).collect::<Vec<_>>());
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        let c = Course::decode(v).unwrap();
        assert!(serde_json::to_vec(&c).unwrap().len() > 2_000_000);
        let cover = c.into_cover();
        let bytes = serde_json::to_vec(&cover).unwrap().len();
        assert!(bytes < 256 * 1024, "{bytes}");
        assert!(cover.slides().next().is_some(), "the slide still shows");
    }

    #[test]
    fn a_cover_that_cannot_fit_has_no_slide() {
        let mut v = minimal();
        let text = "x".repeat(4_900);
        let heavy = |n: u32| {
            (0..200)
                .map(|k| json!({ "id": id(100_000 + n * 1000 + k), "type": "text", "content": { "en": text },
                    "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
                .collect::<Vec<_>>()
        };
        v["scenes"][0]["slides"][0]["blocks"] = json!(heavy(1));
        v["scenes"][0]["slides"][0]["slideMasterId"] = json!(id(2000));
        v["scenes"][0]["slides"][0]["triggers"] = json!([]);
        v["slideMasters"] = json!([{ "id": id(2000), "name": "M", "blocks": heavy(2) }]);
        v["components"] = json!([{ "id": id(3000), "name": "C", "blocks": heavy(3) }]);
        v["scenes"][0]["slides"][0]["blocks"].as_array_mut().unwrap().insert(0, json!({ "id": id(900), "type": "component-instance",
            "componentId": id(3000), "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }));
        let c = Course::decode(v).unwrap();
        let cover = c.into_cover();
        assert!(serde_json::to_vec(&cover).unwrap().len() < COVER_TOTAL_MAX_BYTES);
        assert!(cover.slides().next().is_none(), "falls back to the course's letter");
        assert!(!cover.metadata.title.0.is_empty());
    }

    #[test]
    fn minimal_course_is_valid_and_filled_with_defaults() {
        let c: Course = serde_json::from_value(minimal()).unwrap();
        c.check().unwrap();
        assert_eq!(c.stage_size, StageSize::default());
        assert_eq!(c.theme.colors.primary, Color::hex("#0066cc"));
        assert_eq!(c.navigation.mode, NavigationMode::Linear);
        let back: Course = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn duplicate_ids_across_entities_are_rejected() {
        let mut raw = minimal();
        raw["scenes"][0]["slides"][1]["id"] = json!(id(4)); // collides with the button
        let c: Course = serde_json::from_value(raw).unwrap();
        let errs = c.check().unwrap_err().0;
        assert!(errs.iter().any(|i| i.message.contains("duplicate id")), "{errs:?}");
    }

    #[test]
    fn question_ids_are_unique_across_slides_and_pools() {
        let mut raw = minimal();
        let q = json!({ "id": id(60), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true });
        raw["scenes"][0]["slides"][1] = json!({ "id": id(7), "name": "Q", "type": "quiz", "question": q.clone() });
        raw["scenes"][0]["slides"].as_array_mut().unwrap().push(
            json!({ "id": id(8), "name": "Q2", "type": "quiz", "question": q.clone() }));
        let c: Course = serde_json::from_value(raw.clone()).unwrap();
        let errs = c.check().unwrap_err().0;
        assert!(errs.iter().any(|i| i.message.contains("duplicate id") && i.message.contains("question")), "{errs:?}");

        raw["scenes"][0]["slides"].as_array_mut().unwrap().pop();
        raw["questionPools"] = json!([{ "id": id(61), "name": "P", "drawCount": 1, "questions": [q] }]);
        let c: Course = serde_json::from_value(raw).unwrap();
        assert!(c.check().is_err(), "a pool question may not reuse a quiz slide's question id");
    }

    #[test]
    fn dangling_trigger_references_are_reported() {
        let mut raw = minimal();
        raw["scenes"][0]["slides"][0]["triggers"][0]["actions"] = json!([
            { "type": "goToSlide", "slideId": id(99) },
            { "type": "setState", "targetId": id(4), "state": "glowing" }
        ]);
        let c: Course = serde_json::from_value(raw).unwrap();
        let msgs: Vec<String> = c.check().unwrap_err().0.into_iter().map(|i| i.message).collect();
        assert!(msgs.iter().any(|m| m.contains("unknown slide")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("no state \"glowing\"")), "{msgs:?}");
    }

    /// Pins every reference check in `check_integrity`: one broken
    /// reference of each kind, with the exact path and message reported
    #[test]
    fn every_dangling_reference_kind_is_reported_with_its_path() {
        let b = |n: u32, extra: serde_json::Value| {
            let mut block = json!({ "id": id(n), "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
            block.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            block
        };
        let mut raw = minimal();
        let slide = &mut raw["scenes"][0]["slides"][0];
        slide["slideMasterId"] = json!(id(90));
        slide["freeformInteraction"] = json!({ "type": "hotspot", "correctBlockIds": [id(91)] });
        slide["timeline"] = json!({ "entries": [{ "objectId": id(92), "startTime": 0, "duration": 1 }],
                                    "cuePoints": [{ "id": id(30), "time": 0 }] });
        slide["blocks"].as_array_mut().unwrap().extend([
            b(10, json!({ "type": "component-instance", "componentId": id(93) })),
            b(11, json!({ "type": "character", "characterId": id(94), "pose": "standing" })),
            b(12, json!({ "type": "slider", "variableId": id(95) })),
            b(13, json!({ "type": "dial", "variableId": id(50) })),
            b(14, json!({ "type": "button", "label": { "en": "x" }, "action": { "type": "goToSlide", "target": id(96) } })),
            b(15, json!({ "type": "button", "label": { "en": "x" }, "action": { "type": "goToSlide", "target": id(3) } })),
            b(16, json!({ "type": "button", "label": { "en": "x" }, "action": { "type": "goToSlide" } })),
            b(17, json!({ "type": "hotspot", "action": { "type": "goToSlide", "target": "not an id" } })),
            b(18, json!({ "type": "hotspot", "action": { "type": "showLayer", "target": id(97) } })),
            b(19, json!({ "type": "hotspot", "action": { "type": "showLayer", "target": id(5) } })),
        ]);
        slide["triggers"] = json!([
            { "id": id(20), "event": { "type": "hover", "targetId": id(80) },
              "conditions": [{ "variableId": id(81), "operator": "==", "value": 1 }],
              "actions": [
                { "type": "goToSlide", "slideId": id(82) },
                { "type": "goToScene", "sceneId": id(83) },
                { "type": "hideLayer", "layerId": id(84) },
                { "type": "toggleLayer", "layerId": id(5) },
                { "type": "setVariable", "variableId": id(85), "value": 1 },
                { "type": "playMedia", "objectId": id(86) },
                { "type": "pauseMedia", "objectId": id(4) },
                { "type": "addClass", "targetId": id(87), "className": "x" },
                { "type": "setState", "targetId": id(88), "state": "hover" },
                { "type": "setState", "targetId": id(4), "state": "glowing" },
                { "type": "setState", "targetId": id(4), "state": "hover" }
              ] },
            { "id": id(21), "event": { "type": "dragDrop", "sourceId": id(4), "targetId": id(70) }, "actions": [{ "type": "nextSlide" }] },
            { "id": id(22), "event": { "type": "mediaComplete", "objectId": id(71) }, "actions": [{ "type": "nextSlide" }] },
            { "id": id(23), "event": { "type": "variableChange", "variableId": id(72) }, "actions": [{ "type": "nextSlide" }] },
            { "id": id(24), "event": { "type": "timelineReach", "cuePointId": id(73) }, "actions": [{ "type": "nextSlide" }] },
            { "id": id(25), "event": { "type": "timelineReach", "cuePointId": id(30) }, "actions": [{ "type": "nextSlide" }] },
            { "id": id(26), "event": { "type": "click", "targetId": id(13) }, "actions": [{ "type": "nextSlide" }] }
        ]);
        raw["scenes"][0]["slides"][1] = json!({ "id": id(7), "name": "Pool", "type": "quiz-pool", "poolId": id(74) });
        raw["branchingPaths"] = json!([
            { "id": id(40), "name": "A", "isDefault": true, "steps": [{ "sceneId": id(75) }, { "sceneId": id(2), "slideId": id(76) }] },
            { "id": id(41), "name": "B", "isDefault": true, "steps": [{ "sceneId": id(2), "slideId": id(3) }] }
        ]);
        let c: Course = serde_json::from_value(raw).unwrap();
        let mut got: Vec<String> = c.check().unwrap_err().0.iter().map(|i| i.to_string()).collect();
        got.sort();
        let s = "/scenes/0/slides/0";
        let t0 = format!("{s}/triggers/0");
        let mut want = vec![
            format!("{s}/slideMasterId: refers to unknown slide master \"{}\"", id(90)),
            format!("{s}/freeformInteraction: refers to unknown block \"{}\"", id(91)),
            format!("{s}/timeline: refers to unknown block \"{}\"", id(92)),
            format!("{s}/blocks: refers to unknown component \"{}\"", id(93)),
            format!("{s}/blocks: refers to unknown character \"{}\"", id(94)),
            format!("{s}/blocks: refers to unknown variable \"{}\"", id(95)),
            format!("{s}/blocks: refers to unknown slide \"{}\"", id(96)),
            format!("{s}/blocks: refers to unknown slide \"not an id\""),
            format!("{s}/blocks: refers to unknown layer on this slide \"{}\"", id(97)),
            format!("{t0}: refers to unknown block on this slide \"{}\"", id(80)),
            format!("{t0}: refers to unknown variable \"{}\"", id(81)),
            format!("{t0}: refers to unknown slide \"{}\"", id(82)),
            format!("{t0}: refers to unknown scene \"{}\"", id(83)),
            format!("{t0}: refers to unknown layer on this slide \"{}\"", id(84)),
            format!("{t0}: refers to unknown variable \"{}\"", id(85)),
            format!("{t0}: refers to unknown block on this slide \"{}\"", id(86)),
            format!("{t0}: refers to unknown block on this slide \"{}\"", id(87)),
            format!("{t0}: refers to unknown block on this slide \"{}\"", id(88)),
            format!("{t0}: block \"{}\" has no state \"glowing\"", id(4)),
            format!("{s}/triggers/1: refers to unknown block on this slide \"{}\"", id(70)),
            format!("{s}/triggers/2: refers to unknown block on this slide \"{}\"", id(71)),
            format!("{s}/triggers/3: refers to unknown variable \"{}\"", id(72)),
            format!("{s}/triggers/4: refers to unknown cue point \"{}\"", id(73)),
            format!("/scenes/0/slides/1/poolId: refers to unknown question pool \"{}\"", id(74)),
            format!("/branchingPaths/0: refers to unknown scene \"{}\"", id(75)),
            format!("/branchingPaths/0: refers to unknown slide \"{}\"", id(76)),
            "/branchingPaths: at most one path may be the default".to_string(),
        ];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn primary_language_must_be_supported() {
        let mut raw = minimal();
        raw["metadata"]["language"] = json!("fr");
        let c: Course = serde_json::from_value(raw).unwrap();
        assert!(c.check().is_err());
    }

    /// Hostile nesting in course JSON is refused (by the parser's own depth
    /// limit, then by the group-depth rule) without deep recursion.
    #[test]
    fn deeply_nested_blocks_are_refused_without_overflowing_a_small_stack() {
        for groups in [10usize, 60, 500, 5_000] {
            let open = r#"{"id":"00000000-0000-4000-8000-0000000000aa","type":"group","position":{"x":0,"y":0},"size":{"width":1,"height":1},"children":["#;
            let leaf = r#"{"id":"00000000-0000-4000-8000-0000000000bb","type":"button","label":{"en":"x"},"position":{"x":0,"y":0},"size":{"width":1,"height":1}}"#;
            let nested = format!("{}{leaf}{}", open.repeat(groups), "]}".repeat(groups));
            let mut raw = minimal();
            raw["scenes"][0]["slides"][0]["blocks"] = json!([]);
            let text = serde_json::to_string(&raw).unwrap().replacen("\"blocks\":[]", &format!("\"blocks\":[{nested}]"), 1);
            let got = std::thread::Builder::new().stack_size(1024 * 1024).spawn(move || Course::from_json(&text).is_ok()).unwrap().join().unwrap();
            assert!(!got, "{groups} nested groups must not be accepted");
        }
    }
}
