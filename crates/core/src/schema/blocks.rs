//! Content blocks: the objects that live on a slide.
//!
//! A [`Block`] is the shared geometry and styling in [`BlockBase`] plus a
//! type-specific [`BlockKind`], flattened together on the wire with `type` as
//! the discriminator. Containers hold real child blocks, so nested content is
//! type-checked; tree depth is bounded by [`MAX_GROUP_DEPTH`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::a11y::BlockA11y;
use super::flow::{FlowAlign, FlowItem, FlowJustify, Sides, Track, MAX_TRACKS};
use super::primitives::{d, BlockLocalizedString, BreakpointId, Easing, FontWeight, Position, Size};
use super::styling::{Border, ClipPath, Fill, FontStyle, ImageFilter, Shadow, TextStyle, VerticalAlign};
use crate::limits::*;
use crate::types::{is_safe_asset_path, CaptionSrc, Color, Id, LocaleKey, MediaSrc, SafeKey};
use crate::validate::{Validate, Validator};

// ---------------------------------------------------------------------------
// Object states and motion paths
// ---------------------------------------------------------------------------

/// Built-in state names. Authors may also define custom states.
pub const BUILTIN_STATES: [&str; 8] =
    ["normal", "hover", "selected", "disabled", "hidden", "visited", "drop-correct", "drop-incorrect"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ObjectState {
    pub name: String,
    /// Partial property overrides applied while in this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter_animation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_animation: Option<String>,
}

impl Validate for ObjectState {
    fn validate(&self, v: &mut Validator) {
        v.max_len("name", &self.name, MAX_NAME);
        if let Some(o) = &self.overrides {
            v.count("overrides", o.len(), 0, 50);
            for k in o.keys() {
                v.max_len("overrides", k, 100);
            }
        }
        v.opt_max_len("enterAnimation", &self.enter_animation, 50);
        v.opt_max_len("exitAnimation", &self.exit_animation, 50);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum MotionPathType {
    Line,
    Arc,
    Custom,
    Circle,
    Loop,
}

fn default_motion_ms() -> f64 {
    1000.0
}

fn ease() -> Easing {
    Easing::Ease
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MotionPath {
    pub id: Id,
    pub object_id: Id,
    #[serde(rename = "type")]
    pub kind: MotionPathType,
    /// Bezier points for custom paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<Position>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_position: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_position: Option<Position>,
    /// Milliseconds from slide start; unset starts when the block appears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<f64>,
    /// Milliseconds.
    #[serde(default = "default_motion_ms")]
    pub duration: f64,
    #[serde(default = "ease")]
    pub easing: Easing,
    #[serde(default)]
    pub reverse: bool,
    /// Relative to the object's current position.
    #[serde(default = "d::t")]
    pub relative: bool,
    /// Rotate the object to follow the path direction.
    #[serde(default)]
    pub orient_to_path: bool,
    /// Plays only when a `moveAlongPath` action runs it, not by itself on
    /// the timeline. A relative path then starts from wherever the object is
    /// when it runs, so a second run carries on from the first's end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_trigger: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<BTreeMap<BreakpointId, MotionPathOverride>>,
}

/// One run of a triggered motion path, kept by the player. Times are on the
/// player's path clock (milliseconds since the slide was entered).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRun {
    pub start_ms: f64,
    /// How far the object had already moved when the run began.
    pub base_x: f64,
    pub base_y: f64,
    /// The run has finished and its completion event has fired.
    #[serde(default)]
    pub done: bool,
}

impl MotionPath {
    /// The path's offset from the block's own position at eased progress
    /// `p`.
    ///
    /// Positions are offsets from the block when the path is `relative` (the
    /// default) and stage coordinates of the block's top-left otherwise. The
    /// path runs from `start_position` (the block itself if unset) to
    /// `end_position` (100px to the right if unset):
    ///
    /// - `line`: straight there.
    /// - `arc`: a half circle over the top of the line between them.
    /// - `circle`: a full turn whose diameter is that line, back to the start.
    /// - `loop`: straight there with a loop-the-loop halfway.
    /// - `custom`: through `points` in order, at even speed.
    pub fn point(&self, block_at: &Position, p: f64) -> (f64, f64) {
        let origin = if self.relative { (0.0, 0.0) } else { (block_at.x, block_at.y) };
        let at = |q: &Position| (q.x - origin.0, q.y - origin.1);
        let a = self.start_position.as_ref().map(at).unwrap_or((0.0, 0.0));
        let b = self.end_position.as_ref().map(at).unwrap_or((a.0 + 100.0, a.1));
        let lerp = |p: f64| (a.0 + (b.0 - a.0) * p, a.1 + (b.1 - a.1) * p);
        let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let r = ((b.0 - a.0).hypot(b.1 - a.1)) / 2.0;
        let from = (a.1 - cy).atan2(a.0 - cx);
        let tau = std::f64::consts::TAU;
        match self.kind {
            MotionPathType::Line => lerp(p),
            // Screen y grows downwards, so a growing angle turns clockwise on
            // screen: from the left end that is up and over the top.
            MotionPathType::Arc => {
                let ang = from + std::f64::consts::PI * p;
                (cx + r * ang.cos(), cy + r * ang.sin())
            }
            MotionPathType::Circle => {
                let ang = from + tau * p;
                (cx + r * ang.cos(), cy + r * ang.sin())
            }
            MotionPathType::Loop => {
                let (x, y) = lerp(p);
                // One turn of radius r/3 centred on the halfway point.
                let k = ((p - 0.25) * 2.0).clamp(0.0, 1.0);
                let l = r / 3.0;
                (x + l * (tau * k).sin(), y - l * (1.0 - (tau * k).cos()))
            }
            MotionPathType::Custom => {
                let mut pts = vec![a];
                pts.extend(self.points.iter().flatten().map(at));
                pts.push(b);
                along(&pts, p)
            }
        }
    }

    /// Where a triggered run is, as an offset from the block's own position:
    /// the distance moved before the run plus the path's progress `raw`
    /// (`0..=1`, before easing). A path run backwards goes from its end back
    /// to its start.
    pub fn run_offset(&self, block_at: &Position, base: (f64, f64), raw: f64) -> (f64, f64) {
        let raw = raw.clamp(0.0, 1.0);
        let (x, y) = if self.reverse {
            let end = self.point(block_at, 1.0);
            let now = self.point(block_at, self.easing.apply(1.0 - raw));
            (now.0 - end.0, now.1 - end.1)
        } else {
            self.point(block_at, self.easing.apply(raw))
        };
        if self.relative { (base.0 + x, base.1 + y) } else { (x, y) }
    }
}

/// The point a fraction `p` of the way along the polyline `pts`, by length.
fn along(pts: &[(f64, f64)], p: f64) -> (f64, f64) {
    let lens: Vec<f64> = pts.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).collect();
    let total: f64 = lens.iter().sum();
    if total <= 0.0 {
        return pts[0];
    }
    let mut left = p.clamp(0.0, 1.0) * total;
    for (w, len) in pts.windows(2).zip(&lens) {
        if left <= *len && *len > 0.0 {
            let k = left / len;
            return (w[0].0 + (w[1].0 - w[0].0) * k, w[0].1 + (w[1].1 - w[0].1) * k);
        }
        left -= len;
    }
    pts[pts.len() - 1]
}

/// Sparse per-breakpoint diff over a motion path.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MotionPathOverride {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<MotionPathType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<Position>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_position: Option<Position>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_position: Option<Position>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub easing: Option<Easing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverse: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orient_to_path: Option<bool>,
}

impl Validate for MotionPath {
    fn validate(&self, v: &mut Validator) {
        if let Some(p) = &self.points {
            v.count("points", p.len(), 0, 200);
        }
        v.range("duration", self.duration, 0.0, 60_000.0);
        if let Some(t) = self.start_time {
            v.range("startTime", t, 0.0, 86_400_000.0);
        }
        if let Some(o) = &self.overrides {
            v.at("overrides", |v| {
                for (bp, ov) in o {
                    let key = breakpoint_key(bp);
                    if *ov == MotionPathOverride::default() {
                        v.error(&key, "override entry must set at least one field");
                    }
                    if let Some(p) = &ov.points {
                        v.count(&format!("{key}/points"), p.len(), 0, 200);
                    }
                    v.opt_range(&format!("{key}/duration"), ov.duration, 0.0, 60_000.0);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Characters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CharacterType {
    Illustrated,
    Photographic,
}

fn default_expressions() -> Vec<String> {
    ["neutral", "happy", "sad", "surprised", "thinking"].map(String::from).to_vec()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Character {
    pub id: Id,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: CharacterType,
    /// Pose name to asset id.
    pub poses: BTreeMap<SafeKey, Id>,
    #[serde(default = "default_expressions")]
    pub expressions: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Validate for Character {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.count("poses", self.poses.len(), 0, 200);
        v.count("expressions", self.expressions.len(), 0, 50);
        for e in &self.expressions {
            v.max_len("expressions", e, 50);
        }
        v.count("tags", self.tags.len(), 0, MAX_TAGS);
        for t in &self.tags {
            v.max_len("tags", t, 100);
        }
    }
}

// ---------------------------------------------------------------------------
// Shared block fields
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OutlineStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
    Double,
    None,
}

/// CSS `outline`: drawn outside the border without taking layout space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct Outline {
    pub width: f64,
    pub color: Color,
    pub style: OutlineStyle,
    /// `outline-offset`; negative values inset the outline.
    pub offset: f64,
}

impl Default for Outline {
    fn default() -> Self {
        Self { width: 0.0, color: Color::hex("#000000"), style: OutlineStyle::Solid, offset: 0.0 }
    }
}

impl Validate for Outline {
    fn validate(&self, v: &mut Validator) {
        v.range("width", self.width, 0.0, 50.0);
        v.range("offset", self.offset, -50.0, 50.0);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct BackdropFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blur: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
}

impl Validate for BackdropFilter {
    fn validate(&self, v: &mut Validator) {
        v.opt_range("blur", self.blur, 0.0, 100.0);
        v.opt_range("saturate", self.saturate, 0.0, 5.0);
        v.opt_range("contrast", self.contrast, 0.0, 5.0);
        v.opt_range("brightness", self.brightness, 0.0, 5.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Cursor {
    Default,
    Pointer,
    Grab,
    Text,
    Move,
    Help,
    NotAllowed,
}

fn default_transition_property() -> String {
    "all".into()
}

fn default_transition_ms() -> f64 {
    200.0
}

/// CSS transition used when the block changes state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    #[serde(default = "default_transition_property")]
    pub property: String,
    #[serde(default = "default_transition_ms")]
    pub duration_ms: f64,
    #[serde(default = "ease")]
    pub easing: Easing,
}

impl Validate for Transition {
    fn validate(&self, v: &mut Validator) {
        v.max_len("property", &self.property, 50);
        v.range("durationMs", self.duration_ms, 0.0, 10_000.0);
    }
}

/// When a block is visible along the slide timeline. Absent = windowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TimelineMode {
    /// Visible during `[startSec, startSec + durationSec)`.
    Windowed,
    /// Visible for the whole slide.
    Always,
    /// Appears at `startSec` and stays until the slide ends.
    UntilEnd,
}

/// Matches the player's timeline ceiling (one day).
pub const MAX_TIMELINE_SEC: f64 = 86_400.0;

/// Per-breakpoint text-style diff. Wider enums than [`TextStyle`] because
/// overrides accept a few extra CSS keywords.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct StyleOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_style: Option<OverrideFontStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_align: Option<OverrideTextAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertical_align: Option<VerticalAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_decoration: Option<OverrideTextDecoration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_transform: Option<super::styling::TextTransform>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OverrideFontStyle {
    Normal,
    Italic,
    Oblique,
}

impl From<FontStyle> for OverrideFontStyle {
    fn from(s: FontStyle) -> Self {
        match s {
            FontStyle::Normal => Self::Normal,
            FontStyle::Italic => Self::Italic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OverrideTextAlign {
    Left,
    Center,
    Right,
    Justify,
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum OverrideTextDecoration {
    None,
    Underline,
    LineThrough,
    Overline,
}

impl Validate for StyleOverride {
    fn validate(&self, v: &mut Validator) {
        v.opt_max_len("fontFamily", &self.font_family, 100);
        v.opt_range("fontSize", self.font_size, 1.0, 1000.0);
        v.opt_range("lineHeight", self.line_height, 0.0, 10.0);
        v.opt_range("letterSpacing", self.letter_spacing, -10.0, 50.0);
    }
}

/// Sparse per-breakpoint diff over a block's desktop values.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BlockOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleOverride>,
    /// Grid column span at this breakpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col_span: Option<u32>,
    /// Reading order when a layout collapses to one column; lower = higher.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_order: Option<u32>,
}

impl Validate for BlockOverride {
    fn validate(&self, v: &mut Validator) {
        v.nested("size", &self.size);
        v.opt_range("rotation", self.rotation, 0.0, 360.0);
        v.opt_range("opacity", self.opacity, 0.0, 1.0);
        v.nested("style", &self.style);
        if let Some(c) = self.col_span {
            v.range("colSpan", c.into(), 1.0, 24.0);
        }
        if let Some(s) = self.stack_order {
            v.range("stackOrder", s.into(), 0.0, 999.0);
        }
    }
}

fn breakpoint_key(bp: &BreakpointId) -> String {
    serde_json::to_value(bp).ok().and_then(|x| x.as_str().map(String::from)).unwrap_or_default()
}

fn default_state() -> String {
    "normal".into()
}

/// Geometry, styling and behaviour shared by every block type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct BlockBase {
    pub id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub position: Position,
    pub size: Size,
    /// Degrees.
    #[serde(default)]
    pub rotation: f64,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
    #[serde(default = "d::one")]
    pub opacity: f64,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "d::t")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<Border>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Shadow>,
    #[serde(default)]
    pub layer_order: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y: Option<BlockA11y>,
    #[serde(default)]
    pub states: Vec<ObjectState>,
    #[serde(default = "default_state")]
    pub initial_state: String,
    #[serde(default)]
    pub motion_paths: Vec<MotionPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipPath>,
    /// Surface paint; supersedes `fill` when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Fill>,
    /// Scalar surface colour. When absent, renderers use the block type's
    /// default from [`BlockKind::default_fill`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Color>,
    /// Extra box-shadows, painted after `shadow`.
    #[serde(default)]
    pub shadows: Vec<Shadow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Outline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_filter: Option<BackdropFilter>,
    /// CSS `transform-origin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    /// Seconds before the block enters. Seconds, unlike the slide timeline,
    /// which counts milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_sec: Option<f64>,
    /// Seconds the block stays visible in windowed mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_mode: Option<TimelineMode>,
    /// Column span inside a grid layout; ignored elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_span: Option<u32>,
    /// Sizing inside a flow container (`row`, `column`, `grid`); ignored in
    /// any other parent, where `position` and `size` place the block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<BTreeMap<BreakpointId, BlockOverride>>,
}

impl BlockBase {
    pub fn new(position: Position, size: Size) -> Self {
        Self {
            id: Id::new(),
            name: None,
            position,
            size,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            locked: false,
            visible: true,
            border: None,
            shadow: None,
            layer_order: 0,
            a11y: None,
            states: Vec::new(),
            initial_state: default_state(),
            motion_paths: Vec::new(),
            clip: None,
            background: None,
            fill: None,
            shadows: Vec::new(),
            outline: None,
            backdrop_filter: None,
            transform_origin: None,
            cursor: None,
            transition: None,
            start_sec: None,
            duration_sec: None,
            timeline_mode: None,
            col_span: None,
            flow: None,
            overrides: None,
        }
    }
}

impl Validate for BlockBase {
    fn validate(&self, v: &mut Validator) {
        if let Some(n) = &self.name {
            v.len_between("name", n, 1, MAX_NAME);
        }
        v.nested("size", &self.size);
        v.range("rotation", self.rotation, 0.0, 360.0);
        v.range("opacity", self.opacity, 0.0, 1.0);
        v.nested("border", &self.border);
        v.nested("shadow", &self.shadow);
        v.range("layerOrder", self.layer_order.into(), 0.0, MAX_ITEMS as f64);
        v.nested("a11y", &self.a11y);
        v.each("states", &self.states, 50);
        v.max_len("initialState", &self.initial_state, MAX_NAME);
        v.each("motionPaths", &self.motion_paths, 20);
        v.nested("clip", &self.clip);
        v.nested("background", &self.background);
        v.each("shadows", &self.shadows, 5);
        v.nested("outline", &self.outline);
        v.nested("backdropFilter", &self.backdrop_filter);
        v.opt_max_len("transformOrigin", &self.transform_origin, 50);
        v.nested("transition", &self.transition);
        v.opt_range("startSec", self.start_sec, 0.0, MAX_TIMELINE_SEC);
        v.opt_range("durationSec", self.duration_sec, 0.0, MAX_TIMELINE_SEC);
        if let Some(c) = self.col_span {
            v.range("colSpan", c.into(), 1.0, 24.0);
        }
        v.nested("flow", &self.flow);
        if let Some(o) = &self.overrides {
            v.at("overrides", |v| {
                for (bp, ov) in o {
                    let key = breakpoint_key(bp);
                    if *ov == BlockOverride::default() {
                        v.error(&key, "override entry must set at least one field");
                    }
                    v.nested(&key, ov);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Block kinds
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ImageBlockFit {
    Cover,
    #[default]
    Contain,
    Fill,
    None,
}

/// The part of a picture that shows, as fractions of the whole picture
/// (`x` and `y` from its top left corner), so it holds whatever size the
/// picture is stored at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImageCrop {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Validate for ImageCrop {
    fn validate(&self, v: &mut Validator) {
        v.range("x", self.x, 0.0, 1.0);
        v.range("y", self.y, 0.0, 1.0);
        v.range("width", self.width, 0.001, 1.0);
        v.range("height", self.height, 0.001, 1.0);
        if self.x + self.width > 1.0 + 1e-6 || self.y + self.height > 1.0 + 1e-6 {
            v.error("crop", "must lie inside the picture");
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VideoProvider {
    Youtube,
    Vimeo,
    #[default]
    SelfHosted,
}

/// Most chapters on one video.
pub const MAX_CHAPTERS: usize = 100;

/// A named point in a video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VideoChapter {
    /// Seconds into the video.
    pub at_sec: f64,
    pub title: String,
}

impl Validate for VideoChapter {
    fn validate(&self, v: &mut Validator) {
        v.range("atSec", self.at_sec, 0.0, 86_400.0);
        v.len_between("title", &self.title, 1, MAX_NAME);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ShapeKind {
    Rectangle,
    Circle,
    Triangle,
    Line,
    Arrow,
    Star,
    // The right angle at the bottom left.
    #[serde(rename = "rightTriangle")]
    RightTriangle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ButtonActionType {
    GoToSlide,
    OpenUrl,
    NextSlide,
    PrevSlide,
    Submit,
}

/// `target` is a slide id for `goToSlide` and a URL for `openUrl`. It is a
/// plain string, but course validation checks that a `goToSlide` target names
/// a slide that exists, as it does for trigger actions. The player runs the
/// action when the button is clicked, after the block's click triggers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ButtonAction {
    #[serde(rename = "type")]
    pub kind: ButtonActionType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum HotspotShape {
    #[default]
    Rectangle,
    Circle,
    Polygon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum HotspotActionType {
    GoToSlide,
    ShowLayer,
    ShowFeedback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct HotspotAction {
    #[serde(rename = "type")]
    pub kind: HotspotActionType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum MarkerIcon {
    #[default]
    Pin,
    Info,
    Question,
    Exclamation,
    Star,
    Custom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PopupPosition {
    Top,
    Bottom,
    Left,
    Right,
    #[default]
    Auto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ScrollDirection {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ContainerLayout {
    /// Children are absolutely positioned within the container.
    #[default]
    Free,
    /// Children flow into a CSS grid sized by `colSpan`, or by `columns`.
    Grid,
    /// Children flow left to right (CSS flex, `flex-direction: row`).
    Row,
    /// Children flow top to bottom (CSS flex, `flex-direction: column`).
    Column,
}

impl ContainerLayout {
    /// Whether children are placed by flow, not by their own `position`.
    pub fn is_flow(self) -> bool {
        self != ContainerLayout::Free
    }
}

/// A template slot holds one block or a list, per the template manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SlotFill {
    Many(Vec<Block>),
    One(Box<Block>),
}

fn neutral() -> String {
    "neutral".into()
}
fn hundred() -> f64 {
    100.0
}
fn full_turn() -> f64 {
    360.0
}
fn twelve() -> u32 {
    12
}
fn sixteen() -> f64 {
    16.0
}
// Also the default surface of shapes and buttons (`BlockKind::default_fill`).
// Stored documents rely on these values; see the format rules in `schema`.
fn track_gray() -> Color {
    Color::hex("#cccccc")
}
fn accent_blue() -> Color {
    Color::hex("#0066cc")
}

/// `rename_all` here renames the variants (the `type` tag) only. Fields keep
/// their Rust names unless renamed, so every multi-word field needs an
/// explicit camelCase `rename`; a forgotten one ships as snake_case for good.
/// `wire_names_are_camel_case_and_match_type_name` guards both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BlockKind {
    Text {
        /// Rich-text HTML per locale.
        content: BlockLocalizedString,
        #[serde(default)]
        style: TextStyle,
    },
    Image {
        src: MediaSrc,
        alt: BlockLocalizedString,
        #[serde(default)]
        fit: ImageBlockFit,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<ImageFilter>,
        /// The part of the picture that shows. Without it the whole picture does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<ImageCrop>,
    },
    Video {
        src: MediaSrc,
        #[serde(default)]
        provider: VideoProvider,
        #[serde(default)]
        autoplay: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        captions: Option<BTreeMap<LocaleKey, CaptionSrc>>,
        /// Named points in the video, for the player's chapter list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chapters: Vec<VideoChapter>,
        /// Where playback starts and stops, in ms into the file. The file
        /// itself is left whole.
        #[serde(default, rename = "trimStartMs", skip_serializing_if = "Option::is_none")]
        trim_start_ms: Option<u32>,
        #[serde(default, rename = "trimEndMs", skip_serializing_if = "Option::is_none")]
        trim_end_ms: Option<u32>,
    },
    Audio {
        src: MediaSrc,
        #[serde(default)]
        autoplay: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceover: Option<BTreeMap<LocaleKey, MediaSrc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        captions: Option<BTreeMap<LocaleKey, CaptionSrc>>,
        /// Show native player controls; otherwise the audio is timeline-only.
        #[serde(default, rename = "showOnCanvas", skip_serializing_if = "Option::is_none")]
        show_on_canvas: Option<bool>,
    },
    Shape {
        shape: ShapeKind,
        /// Key into the bundled icon registry, painted over the fill.
        #[serde(default, rename = "iconId", skip_serializing_if = "Option::is_none")]
        icon_id: Option<String>,
        /// Icon stroke colour; absent = inherit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Color>,
    },
    Button {
        label: BlockLocalizedString,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<TextStyle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<ButtonAction>,
    },
    Hotspot {
        #[serde(default)]
        shape: HotspotShape,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        points: Option<Vec<Position>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<BlockLocalizedString>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<HotspotAction>,
    },
    Embed {
        html: String,
    },
    Slider {
        #[serde(default)]
        min: f64,
        #[serde(default = "hundred")]
        max: f64,
        #[serde(default = "d::one")]
        step: f64,
        #[serde(default, rename = "defaultValue")]
        default_value: f64,
        /// Variable the value is bound to.
        #[serde(default, rename = "variableId", skip_serializing_if = "Option::is_none")]
        variable_id: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<BlockLocalizedString>,
        #[serde(default = "d::t", rename = "showValue")]
        show_value: bool,
        #[serde(default = "track_gray", rename = "trackColor")]
        track_color: Color,
        #[serde(default = "accent_blue", rename = "fillColor")]
        fill_color: Color,
    },
    Dial {
        #[serde(default)]
        min: f64,
        #[serde(default = "full_turn")]
        max: f64,
        #[serde(default = "d::one")]
        step: f64,
        #[serde(default, rename = "defaultValue")]
        default_value: f64,
        #[serde(default, rename = "variableId", skip_serializing_if = "Option::is_none")]
        variable_id: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<BlockLocalizedString>,
        #[serde(default = "track_gray", rename = "trackColor")]
        track_color: Color,
        #[serde(default = "accent_blue", rename = "fillColor")]
        fill_color: Color,
    },
    Marker {
        #[serde(default)]
        icon: MarkerIcon,
        #[serde(default, rename = "customIcon", skip_serializing_if = "Option::is_none")]
        custom_icon: Option<MediaSrc>,
        label: BlockLocalizedString,
        content: BlockLocalizedString,
        #[serde(default, rename = "popupPosition")]
        popup_position: PopupPosition,
        /// The dot's colour; the theme's primary colour when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Color>,
    },
    ScrollPanel {
        #[serde(default, rename = "innerBlocks")]
        inner_blocks: Vec<Block>,
        #[serde(default, rename = "scrollDirection")]
        scroll_direction: ScrollDirection,
        #[serde(default = "d::t", rename = "showScrollbar")]
        show_scrollbar: bool,
    },
    Character {
        #[serde(rename = "characterId")]
        character_id: Id,
        pose: String,
        #[serde(default = "neutral")]
        expression: String,
        #[serde(default)]
        mirrored: bool,
    },
    Svg {
        src: String,
        /// Inline markup, as an alternative to `src`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        markup: Option<String>,
    },
    /// Children use coordinates relative to the group origin.
    Group {
        #[serde(default)]
        children: Vec<Block>,
    },
    /// Instance of a course-level [`Component`]; renders the master's tree.
    ComponentInstance {
        #[serde(rename = "componentId")]
        component_id: Id,
    },
    Container {
        #[serde(default)]
        layout: ContainerLayout,
        #[serde(default = "twelve")]
        cols: u32,
        #[serde(default = "sixteen")]
        gutter: f64,
        #[serde(default)]
        padding: f64,
        #[serde(default)]
        children: Vec<Block>,
        /// Space between children in a row or column; in a grid, the default
        /// for `rowGap` and `columnGap` (which fall back to `gutter`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<f64>,
        #[serde(default, rename = "rowGap", skip_serializing_if = "Option::is_none")]
        row_gap: Option<f64>,
        #[serde(default, rename = "columnGap", skip_serializing_if = "Option::is_none")]
        column_gap: Option<f64>,
        /// Per-side padding; wins over `padding`.
        #[serde(default, rename = "paddingSides", skip_serializing_if = "Option::is_none")]
        padding_sides: Option<Sides>,
        /// Cross-axis alignment of children; `start` when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<FlowAlign>,
        /// Main-axis distribution of a row or column; `start` when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        justify: Option<FlowJustify>,
        /// Let a row or column start a new line instead of overflowing.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wrap: bool,
        /// Explicit grid column tracks; wins over `cols`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<Vec<Track>>,
        /// Hide what overflows the container's box (CSS `overflow: hidden`).
        /// Not `clip`: that name is the block's clip-path mask.
        #[serde(default, rename = "clipContent", skip_serializing_if = "std::ops::Not::not")]
        clip_content: bool,
    },
    /// A templated block laid out by its template, not by geometry.
    TemplateInstance {
        #[serde(rename = "templateId")]
        template_id: String,
        /// Manifest version at author time (semver).
        #[serde(rename = "templateVersion")]
        template_version: String,
        slots: BTreeMap<SafeKey, SlotFill>,
        /// Template-specific settings, validated by the template itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config: Option<BTreeMap<SafeKey, serde_json::Value>>,
    },
}

impl BlockKind {
    /// The `type` discriminator as written on the wire.
    pub fn type_name(&self) -> &'static str {
        match self {
            BlockKind::Text { .. } => "text",
            BlockKind::Image { .. } => "image",
            BlockKind::Video { .. } => "video",
            BlockKind::Audio { .. } => "audio",
            BlockKind::Shape { .. } => "shape",
            BlockKind::Button { .. } => "button",
            BlockKind::Hotspot { .. } => "hotspot",
            BlockKind::Embed { .. } => "embed",
            BlockKind::Slider { .. } => "slider",
            BlockKind::Dial { .. } => "dial",
            BlockKind::Marker { .. } => "marker",
            BlockKind::ScrollPanel { .. } => "scroll-panel",
            BlockKind::Character { .. } => "character",
            BlockKind::Svg { .. } => "svg",
            BlockKind::Group { .. } => "group",
            BlockKind::ComponentInstance { .. } => "component-instance",
            BlockKind::Container { .. } => "container",
            BlockKind::TemplateInstance { .. } => "template-instance",
        }
    }

    /// Surface colour used when the block sets neither `fill` nor `background`.
    pub fn default_fill(&self) -> Option<Color> {
        match self {
            BlockKind::Shape { .. } => Some(track_gray()),
            BlockKind::Button { .. } => Some(accent_blue()),
            _ => None,
        }
    }

    /// Direct child blocks, for kinds that contain other blocks.
    pub fn children(&self) -> Vec<&Block> {
        match self {
            BlockKind::Group { children } | BlockKind::Container { children, .. } => children.iter().collect(),
            BlockKind::ScrollPanel { inner_blocks, .. } => inner_blocks.iter().collect(),
            BlockKind::TemplateInstance { slots, .. } => slots
                .values()
                .flat_map(|s| match s {
                    SlotFill::One(b) => vec![b.as_ref()],
                    SlotFill::Many(bs) => bs.iter().collect(),
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Block {
    #[serde(flatten)]
    pub base: BlockBase,
    #[serde(flatten)]
    pub kind: BlockKind,
}

impl Block {
    pub fn new(position: Position, size: Size, kind: BlockKind) -> Self {
        let mut base = BlockBase::new(position, size);
        base.id = Id::with_prefix(kind.type_name().split('-').next().unwrap_or("block"));
        Self { base, kind }
    }

    pub fn id(&self) -> &Id {
        &self.base.id
    }

    /// Nesting depth of this subtree; a leaf is 0.
    pub fn depth(&self) -> usize {
        let mut max = 0;
        let mut stack: Vec<(&Block, usize)> = vec![(self, 0)];
        while let Some((b, d)) = stack.pop() {
            max = max.max(d);
            stack.extend(b.kind.children().into_iter().map(|c| (c, d + 1)));
        }
        max
    }

    /// Visit this block and every descendant, depth-first.
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Block)) {
        f(self);
        for c in self.kind.children() {
            c.walk(f);
        }
    }
}

static TEMPLATE_ID_RX: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^[a-z0-9-]{1,64}$").unwrap());
static SEMVER_RX: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap());

fn has_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    let Some(colon) = s.find(':') else { return false };
    colon > 0
        && b[0].is_ascii_alphabetic()
        && b[..colon].iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
}

/// `openUrl` targets must be https:// or a safe relative path. Every other
/// action carries a slide / layer / feedback id and may not look like a URL.
pub fn is_safe_action_target(open_url: bool, target: &str) -> bool {
    if !open_url {
        return !has_scheme(target);
    }
    let absolute = has_scheme(target) && target.find(':') < Some(target.find('/').unwrap_or(usize::MAX));
    if absolute {
        target.starts_with("https://") && target.len() > 8 && !target.contains(char::is_whitespace)
    } else {
        is_safe_asset_path(target)
    }
}

fn validate_target(v: &mut Validator, open_url: bool, target: &Option<String>) {
    if let Some(t) = target {
        v.max_len("action/target", t, MAX_URL);
        if !is_safe_action_target(open_url, t) {
            v.error(
                "action/target",
                if open_url { "openUrl requires an https:// URL or relative path" } else { "must be an id, not a URL" },
            );
        }
    }
}

fn validate_blocks(v: &mut Validator, field: &str, blocks: &[Block]) {
    v.each(field, blocks, MAX_ITEMS);
}

impl Validate for Block {
    fn validate(&self, v: &mut Validator) {
        self.base.validate(v);
        match &self.kind {
            BlockKind::Text { content, style } => {
                v.nested("content", content);
                v.nested("style", style);
            }
            BlockKind::Image { alt, filter, crop, .. } => {
                v.nested("alt", alt);
                v.nested("filter", filter);
                v.nested("crop", crop);
            }
            BlockKind::Video { chapters, trim_start_ms, trim_end_ms, .. } => {
                if trim_end_ms.is_some_and(|end| end <= trim_start_ms.unwrap_or(0)) {
                    v.error("trimEndMs", "must be after the start");
                }
                v.each("chapters", chapters, MAX_CHAPTERS);
            }
            BlockKind::Audio { .. } => {}
            BlockKind::Shape { icon_id, .. } => {
                if icon_id.as_deref().is_some_and(|i| !TEMPLATE_ID_RX.is_match(i)) {
                    v.error("iconId", "must be kebab-case, at most 64 characters");
                }
            }
            BlockKind::Button { label, style, action } => {
                v.nested("label", label);
                v.nested("style", style);
                if let Some(a) = action {
                    validate_target(v, a.kind == ButtonActionType::OpenUrl, &a.target);
                }
            }
            BlockKind::Hotspot { points, feedback, action, .. } => {
                if let Some(p) = points {
                    v.count("points", p.len(), 0, 100);
                }
                v.nested("feedback", feedback);
                if let Some(a) = action {
                    validate_target(v, false, &a.target);
                }
            }
            BlockKind::Embed { html } => v.max_len("html", html, MAX_BLOCK_BLOB),
            BlockKind::Slider { min, max, step, label, .. } | BlockKind::Dial { min, max, step, label, .. } => {
                validate_range_control(v, *min, *max, *step, label)
            }
            BlockKind::Marker { label, content, .. } => {
                v.nested("label", label);
                v.nested("content", content);
            }
            BlockKind::ScrollPanel { inner_blocks, .. } => validate_blocks(v, "innerBlocks", inner_blocks),
            BlockKind::Character { pose, expression, .. } => {
                v.max_len("pose", pose, 100);
                v.max_len("expression", expression, 50);
            }
            BlockKind::Svg { src, markup } => {
                v.max_len("src", src, MAX_URL);
                v.opt_max_len("markup", markup, MAX_BLOCK_BLOB);
            }
            BlockKind::Group { children } => validate_blocks(v, "children", children),
            BlockKind::ComponentInstance { .. } => {}
            BlockKind::Container { cols, gutter, padding, children, gap, row_gap, column_gap, padding_sides, columns, .. } => {
                v.range("cols", (*cols).into(), 1.0, 24.0);
                v.range("gutter", *gutter, 0.0, 200.0);
                v.range("padding", *padding, 0.0, 500.0);
                v.opt_range("gap", *gap, 0.0, 200.0);
                v.opt_range("rowGap", *row_gap, 0.0, 200.0);
                v.opt_range("columnGap", *column_gap, 0.0, 200.0);
                v.nested("paddingSides", padding_sides);
                if let Some(c) = columns {
                    v.count("columns", c.len(), 1, MAX_TRACKS);
                    v.at("columns", |v| c.iter().enumerate().for_each(|(i, t)| v.nested(&i.to_string(), t)));
                }
                validate_blocks(v, "children", children);
            }
            BlockKind::TemplateInstance { template_id, template_version, slots, config } => {
                validate_template_instance(v, template_id, template_version, slots, config.as_ref())
            }
        }
    }
}

/// Slider and dial share their range rules.
fn validate_range_control(v: &mut Validator, min: f64, max: f64, step: f64, label: &Option<BlockLocalizedString>) {
    v.positive("step", step);
    if min > max {
        v.error("min", "must not exceed max");
    }
    v.nested("label", label);
}

fn validate_template_instance(
    v: &mut Validator,
    template_id: &str,
    template_version: &str,
    slots: &BTreeMap<SafeKey, SlotFill>,
    config: Option<&BTreeMap<SafeKey, serde_json::Value>>,
) {
    if !TEMPLATE_ID_RX.is_match(template_id) {
        v.error("templateId", "must be kebab-case, at most 64 characters");
    }
    if !SEMVER_RX.is_match(template_version) {
        v.error("templateVersion", "must be semver, e.g. 1.0.0");
    }
    v.at("slots", |v| {
        for (k, fill) in slots {
            match fill {
                SlotFill::One(b) => v.nested(k.as_str(), b.as_ref()),
                SlotFill::Many(bs) => validate_blocks(v, k.as_str(), bs),
            }
        }
    });
    if let Some(c) = config {
        v.count("config", c.len(), 0, MAX_RECORD_KEYS);
    }
}

/// Validate a top-level block list, including the group-depth bound.
pub fn validate_block_list(v: &mut Validator, field: &str, blocks: &[Block]) {
    validate_blocks(v, field, blocks);
    for (i, b) in blocks.iter().enumerate() {
        if b.depth() > MAX_GROUP_DEPTH {
            v.error(&format!("{field}/{i}"), format!("blocks may nest at most {MAX_GROUP_DEPTH} levels deep"));
        }
    }
}

// ---------------------------------------------------------------------------
// Masters and components
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlaceholderType {
    Text,
    Image,
    Media,
    #[default]
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Placeholder {
    pub id: Id,
    pub name: String,
    pub position: Position,
    pub size: Size,
    #[serde(default, rename = "type")]
    pub kind: PlaceholderType,
}

impl Validate for Placeholder {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.nested("size", &self.size);
    }
}

/// Reusable slide layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SlideMaster {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<super::primitives::Background>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y: Option<super::a11y::A11yConfig>,
    #[serde(default)]
    pub placeholders: Vec<Placeholder>,
}

impl Validate for SlideMaster {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        validate_block_list(v, "blocks", &self.blocks);
        v.nested("background", &self.background);
        v.nested("a11y", &self.a11y);
        v.each("placeholders", &self.placeholders, 50);
    }
}

fn default_component_width() -> f64 {
    240.0
}
fn default_component_height() -> f64 {
    80.0
}

/// Reusable block subtree; instances scale it to their own bounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Component {
    pub id: Id,
    pub name: String,
    #[serde(default = "default_component_width")]
    pub width: f64,
    #[serde(default = "default_component_height")]
    pub height: f64,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

impl Validate for Component {
    fn validate(&self, v: &mut Validator) {
        v.len_between("name", &self.name, 1, MAX_NAME);
        v.positive("width", self.width);
        v.positive("height", self.height);
        validate_block_list(v, "blocks", &self.blocks);
    }
}

#[cfg(test)]
mod tests {
    use super::super::flow::Sizing;
    use super::*;
    use serde_json::json;

    fn uuid(n: u8) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    #[test]
    fn text_block_round_trips_with_defaults() {
        let raw = json!({
            "id": format!("text-{}", uuid(1)), "type": "text",
            "position": { "x": 10, "y": 20 }, "size": { "width": 100, "height": 40 },
            "content": { "en": "<p>Hello</p>" }
        });
        let b: Block = serde_json::from_value(raw).unwrap();
        assert!(b.base.visible);
        assert_eq!(b.base.opacity, 1.0);
        let BlockKind::Text { style, .. } = &b.kind else { panic!() };
        assert_eq!(style.font_family, "Inter");
        assert!(b.check().is_ok());
        let back: Block = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn nested_children_are_typed_and_depth_bounded() {
        let mut leaf = json!({ "id": uuid(9), "type": "shape", "shape": "circle",
            "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } });
        for i in 0..10 {
            leaf = json!({ "id": uuid(i), "type": "group", "children": [leaf],
                "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } });
        }
        let b: Block = serde_json::from_value(leaf).unwrap();
        assert_eq!(b.depth(), 10);
        let mut v = Validator::default();
        validate_block_list(&mut v, "blocks", std::slice::from_ref(&b));
        assert!(v.issues().iter().any(|i| i.path == "/blocks/0"));
    }

    #[test]
    fn unsafe_action_targets_are_rejected() {
        assert!(is_safe_action_target(true, "https://example.com"));
        assert!(!is_safe_action_target(true, "javascript:alert(1)"));
        assert!(!is_safe_action_target(true, "http://example.com"));
        assert!(is_safe_action_target(false, "slide-12"));
        assert!(!is_safe_action_target(false, "javascript:alert(1)"));
    }

    #[test]
    fn bad_media_src_fails_to_decode() {
        let raw = json!({ "id": uuid(1), "type": "image", "src": "data:image/png;base64,AA", "alt": {},
            "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } });
        assert!(serde_json::from_value::<Block>(raw).is_err());
    }

    /// One sample of every block kind, with its optional fields set.
    fn every_kind() -> Vec<serde_json::Value> {
        let geo = json!({ "position": { "x": 0, "y": 0 }, "size": { "width": 1, "height": 1 } });
        let en = json!({ "en": "x" });
        let child = json!({ "id": uuid(99), "type": "embed", "html": "", "position": geo["position"], "size": geo["size"] });
        let kinds = [
            json!({ "type": "text", "content": en }),
            json!({ "type": "image", "src": "a.png", "alt": en, "fit": "cover" }),
            json!({ "type": "video", "src": "a.mp4", "provider": "self-hosted", "captions": { "en": "a.vtt" } }),
            json!({ "type": "audio", "src": "a.mp3", "voiceover": { "en": "b.mp3" }, "captions": { "en": "a.vtt" }, "showOnCanvas": true }),
            json!({ "type": "shape", "shape": "star", "iconId": "info", "color": "#fff" }),
            json!({ "type": "button", "label": en, "action": { "type": "nextSlide" } }),
            json!({ "type": "hotspot", "points": [], "feedback": en, "action": { "type": "showFeedback" } }),
            json!({ "type": "embed", "html": "<b>x</b>" }),
            json!({ "type": "slider", "variableId": uuid(50), "label": en }),
            json!({ "type": "dial", "variableId": uuid(50), "label": en }),
            json!({ "type": "marker", "customIcon": "i.png", "label": en, "content": en, "popupPosition": "top" }),
            json!({ "type": "scroll-panel", "innerBlocks": [child], "scrollDirection": "both" }),
            json!({ "type": "character", "characterId": uuid(51), "pose": "standing" }),
            json!({ "type": "svg", "src": "a.svg", "markup": "<svg/>" }),
            json!({ "type": "group", "children": [child] }),
            json!({ "type": "component-instance", "componentId": uuid(52) }),
            json!({ "type": "container", "layout": "grid", "children": [child] }),
            json!({ "type": "template-instance", "templateId": "hero", "templateVersion": "1.0.0",
                "slots": { "title": child }, "config": { "dark": true } }),
        ];
        kinds
            .into_iter()
            .enumerate()
            .map(|(i, mut k)| {
                k["id"] = json!(uuid(i as u8 + 1));
                k["position"] = geo["position"].clone();
                k["size"] = geo["size"].clone();
                k
            })
            .collect()
    }

    fn snake_keys(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    if k.contains('_') {
                        out.push(k.clone());
                    }
                    snake_keys(x, out);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| snake_keys(x, out)),
            _ => {}
        }
    }

    #[test]
    fn wire_names_are_camel_case_and_match_type_name() {
        let samples = every_kind();
        assert_eq!(samples.len(), 18, "add the new block kind to every_kind()");
        for raw in samples {
            let b: Block = serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert_eq!(b.kind.type_name(), raw["type"], "type_name() disagrees with the serde tag");
            let back = serde_json::to_value(&b).unwrap();
            for key in raw.as_object().unwrap().keys() {
                assert!(back.get(key).is_some(), "\"{key}\" of {} was not read back; missing rename?", raw["type"]);
            }
            let mut snake = Vec::new();
            snake_keys(&back, &mut snake);
            assert!(snake.is_empty(), "snake_case keys on the wire for {}: {snake:?}", raw["type"]);
        }
    }

    /// Pins the per-kind checks in `impl Validate for Block`: one invalid
    /// sample per kind that has any, with every issue's path and message.
    #[test]
    fn per_kind_validation_issues() {
        let geo = |mut k: serde_json::Value, n: u8| {
            k["id"] = json!(uuid(n));
            k["position"] = json!({ "x": 0, "y": 0 });
            k["size"] = json!({ "width": 1, "height": 1 });
            k
        };
        let bad_child = geo(json!({ "type": "shape", "shape": "star", "iconId": "Not Kebab" }), 90);
        let samples = [
            json!({ "type": "shape", "shape": "star", "iconId": "Not Kebab" }),
            json!({ "type": "button", "label": {}, "action": { "type": "openUrl", "target": "javascript:x" } }),
            json!({ "type": "button", "label": {}, "action": { "type": "goToSlide", "target": "https://x.org" } }),
            json!({ "type": "hotspot", "action": { "type": "showFeedback", "target": "https://x.org" } }),
            json!({ "type": "slider", "min": 5, "max": 1, "step": 0 }),
            json!({ "type": "dial", "min": 5, "max": 1, "step": -1 }),
            json!({ "type": "character", "characterId": uuid(51), "pose": "p".repeat(101), "expression": "e".repeat(51) }),
            json!({ "type": "svg", "src": "s".repeat(MAX_URL + 1) }),
            json!({ "type": "scroll-panel", "innerBlocks": [bad_child] }),
            json!({ "type": "group", "children": [bad_child] }),
            json!({ "type": "container", "cols": 0, "gutter": -1, "padding": 501, "children": [bad_child] }),
            json!({ "type": "template-instance", "templateId": "Bad", "templateVersion": "1",
                "slots": { "one": bad_child, "many": [bad_child] } }),
        ];
        let mut got = Vec::new();
        for (i, raw) in samples.into_iter().enumerate() {
            let b: Block = serde_json::from_value(geo(raw.clone(), i as u8 + 1)).unwrap_or_else(|e| panic!("{raw}: {e}"));
            let mut v = Validator::default();
            v.nested(&i.to_string(), &b);
            got.extend(v.issues().iter().map(|i| i.to_string()));
        }
        let kebab = "must be kebab-case, at most 64 characters";
        let want = [
            format!("/0/iconId: {kebab}"),
            "/1/action/target: openUrl requires an https:// URL or relative path".to_string(),
            "/2/action/target: must be an id, not a URL".to_string(),
            "/3/action/target: must be an id, not a URL".to_string(),
            "/4/step: must be positive (got 0)".to_string(),
            "/4/min: must not exceed max".to_string(),
            "/5/step: must be positive (got -1)".to_string(),
            "/5/min: must not exceed max".to_string(),
            "/6/pose: must be at most 100 characters (got 101)".to_string(),
            "/6/expression: must be at most 50 characters (got 51)".to_string(),
            format!("/7/src: must be at most {MAX_URL} characters (got {})", MAX_URL + 1),
            format!("/8/innerBlocks/0/iconId: {kebab}"),
            format!("/9/children/0/iconId: {kebab}"),
            "/10/cols: must be between 1 and 24 (got 0)".to_string(),
            "/10/gutter: must be between 0 and 200 (got -1)".to_string(),
            "/10/padding: must be between 0 and 500 (got 501)".to_string(),
            format!("/10/children/0/iconId: {kebab}"),
            format!("/11/templateId: {kebab}"),
            "/11/templateVersion: must be semver, e.g. 1.0.0".to_string(),
            format!("/11/slots/many/0/iconId: {kebab}"),
            format!("/11/slots/one/iconId: {kebab}"),
        ];
        assert_eq!(got, want);
    }

    fn flow_block(extra: serde_json::Value) -> serde_json::Value {
        let mut b = json!({ "id": uuid(1), "type": "container", "position": { "x": 0, "y": 0 },
            "size": { "width": 100, "height": 100 } });
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        b
    }

    /// A container stored before flow layout existed decodes to the same
    /// values and writes back none of the new keys.
    #[test]
    fn containers_from_before_flow_layout_are_unchanged() {
        for raw in [
            flow_block(json!({})),
            flow_block(json!({ "layout": "grid", "cols": 3, "gutter": 4, "padding": 2 })),
        ] {
            let b: Block = serde_json::from_value(raw).unwrap();
            let back = serde_json::to_value(&b).unwrap();
            for key in ["gap", "rowGap", "columnGap", "paddingSides", "align", "justify", "wrap", "columns", "clipContent", "flow"] {
                assert!(back.get(key).is_none(), "{key} appeared on an old container: {back}");
            }
            assert_eq!(serde_json::from_value::<Block>(back).unwrap(), b);
            assert!(b.check().is_ok());
        }
    }

    #[test]
    fn flow_containers_and_children_round_trip() {
        let child = json!({ "id": uuid(2), "type": "embed", "html": "", "position": { "x": 0, "y": 0 },
            "size": { "width": 50, "height": 20 }, "colSpan": 2,
            "flow": { "width": "fill", "height": { "fixed": 80 }, "minWidth": 10, "maxWidth": 400,
                      "grow": 2, "alignSelf": "center", "rowSpan": 2 } });
        let raw = flow_block(json!({
            "layout": "row", "gap": 12.0, "paddingSides": { "top": 8.0, "left": 16.0, "right": 0.0, "bottom": 0.0 }, "align": "center",
            "justify": "space-between", "wrap": true, "clipContent": true, "children": [child],
            "columns": [{ "fr": 1.0 }, { "px": 200.0 }, "auto"], "rowGap": 4.0, "columnGap": 6.0,
        }));
        let b: Block = serde_json::from_value(raw.clone()).unwrap();
        let BlockKind::Container { layout, justify, columns, padding_sides, children, .. } = &b.kind else { panic!() };
        assert_eq!(*layout, ContainerLayout::Row);
        assert_eq!(*justify, Some(FlowJustify::SpaceBetween));
        assert_eq!(columns.as_deref(), Some(&[Track::Fr(1.0), Track::Px(200.0), Track::Auto][..]));
        assert_eq!(padding_sides.unwrap().right, 0.0);
        let item = children[0].base.flow.as_ref().unwrap();
        assert_eq!((item.width, item.height), (Some(Sizing::Fill), Some(Sizing::Fixed(80.0))));
        assert!(b.check().is_ok());
        let back = serde_json::to_value(&b).unwrap();
        for (k, v) in raw.as_object().unwrap().iter().filter(|(k, _)| !["children", "id", "type", "position", "size"].contains(&k.as_str())) {
            assert_eq!(&back[k], v, "{k}");
        }
        assert_eq!(serde_json::from_value::<Block>(back).unwrap(), b);
    }

    #[test]
    fn flow_values_are_typed_and_ranged() {
        // Free-form CSS never decodes.
        for bad in [
            json!({ "align": "flex-start" }),
            json!({ "justify": "left; color:red" }),
            json!({ "columns": ["1fr"] }),
            json!({ "columns": [{ "em": 3 }] }),
            json!({ "flow": { "width": "calc(100% - 4px)" } }),
        ] {
            let raw = if bad.get("flow").is_some() {
                let mut b = flow_block(json!({ "layout": "column" }));
                b["flow"] = bad["flow"].clone();
                b
            } else {
                flow_block(bad.clone())
            };
            assert!(serde_json::from_value::<Block>(raw).is_err(), "{bad}");
        }
        let raw = flow_block(json!({
            "layout": "grid", "gap": 201, "rowGap": -1, "paddingSides": { "top": 501 },
            "columns": [{ "fr": 0 }, { "px": 0 }], "flow": { "grow": -1, "minWidth": 9, "maxWidth": 3, "rowSpan": 0,
            "width": { "fixed": 0 } },
        }));
        let b: Block = serde_json::from_value(raw).unwrap();
        let got: Vec<String> = b.check().unwrap_err().0.iter().map(|i| i.to_string()).collect();
        for want in [
            "/gap: must be between 0 and 200 (got 201)",
            "/rowGap: must be between 0 and 200 (got -1)",
            "/paddingSides/top: must be between 0 and 500 (got 501)",
            "/columns/0/fr: must be between 0.1 and 100 (got 0)",
            "/columns/1/px: must be between 1 and 10000 (got 0)",
            "/flow/grow: must be between 0 and 100 (got -1)",
            "/flow/rowSpan: must be between 1 and 24 (got 0)",
            "/flow/minWidth: must not exceed maxWidth",
            "/flow/width/fixed: must be between 1 and 10000 (got 0)",
        ] {
            assert!(got.iter().any(|g| g == want), "missing {want} in {got:?}");
        }
        let too_many = flow_block(json!({ "layout": "grid", "columns": vec![json!("auto"); 25] }));
        assert!(serde_json::from_value::<Block>(too_many).unwrap().check().is_err());
    }

    #[test]
    fn flow_containers_nest_to_a_real_slides_depth() {
        let mut leaf = json!({ "id": uuid(99), "type": "embed", "html": "", "position": { "x": 0, "y": 0 },
            "size": { "width": 1, "height": 1 } });
        for i in 0..MAX_GROUP_DEPTH {
            leaf = flow_block(json!({ "layout": if i % 2 == 0 { "row" } else { "column" }, "children": [leaf] }));
            leaf["id"] = json!(uuid(i as u8));
        }
        let b: Block = serde_json::from_value(leaf).unwrap();
        let mut v = Validator::default();
        validate_block_list(&mut v, "blocks", std::slice::from_ref(&b));
        assert!(v.issues().is_empty(), "{:?}", v.issues());
    }

    #[test]
    fn kind_default_fill() {
        let b = Block::new(Position::default(), Size { width: 1.0, height: 1.0 },
            BlockKind::Shape { shape: ShapeKind::Star, icon_id: None, color: None });
        assert_eq!(b.kind.default_fill(), Some(Color::hex("#cccccc")));
        assert!(b.id().as_str().starts_with("shape-"));
    }
}
