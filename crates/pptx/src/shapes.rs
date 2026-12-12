//! The shape tree: `p:sp`, `p:pic`, `p:cxnSp`, `p:grpSp` and
//! `p:graphicFrame` become SCORMCraft blocks.
//!
//! Decisions worth knowing:
//!
//! - A shape that has both a fill or outline and text becomes two blocks,
//!   a shape and a text block over it, since SCORMCraft shapes carry no text.
//! - Groups stay groups (children relative to the group, rotation and
//!   flips on the group). Below the schema's nesting limit they are
//!   flattened with their transforms applied instead.
//! - Lines become thin rotated rectangles (or `Line` shapes when hairline),
//!   so any thickness and angle renders.
//! - Placeholders take position, size, fill, outline, text style and text
//!   box properties from the layout, then the master.
//! - Anything not recognised is ignored; what is dropped or approximated is
//!   reported in the import notes.

mod table;

use std::collections::HashMap;

use scormcraft_core::schema::{BorderStyle, 
    Block, BlockKind, Sides, ClipPath, ClipPreset, ClipPresetParams, Fill, ImageBlockFit, ImageCrop, ImageFit, Localized, Position, ShapeKind, Size, VideoProvider,
};
use scormcraft_core::{Color, Id, LocaleKey, MediaSrc};
use roxmltree::Node;
use scormcraft_core::limits::MAX_BLOCK_BLOB;

use crate::color::Palette;
use crate::deck::Deck;
use crate::geom::{self, Plan, Space, Xfrm};
use crate::notes::Notes;
use crate::paint::{self, Line, Paint};
use crate::rels::{link_of, Link, Rels};
use crate::text::{self, BodyProps, LstStyle, RProps, TextBody, TextEnv};
use crate::xml;

/// Most blocks one slide may produce (the schema's list limit).
pub const MAX_BLOCKS: usize = 500;
/// Group nesting kept as groups; deeper groups are flattened.
const MAX_GROUP_NEST: usize = 3;
/// Shape trees nest at most this deep, whatever they hold; deeper content is
/// skipped before it is walked, so the recursion stays shallow.
const MAX_WALK_NEST: usize = 24;
/// Text per block, with room for the markup the sanitiser may add.
const MAX_TEXT_CHARS: usize = 4_800;
/// Tallest a cropped picture's uncropped box may grow, as a multiple of the frame.
const MAX_CROP_ZOOM: f64 = 20.0;

/// A placeholder shape on a layout or master.
#[derive(Debug, Clone, Copy)]
pub struct Ph<'d> {
    pub kind: &'d str,
    pub idx: Option<&'d str>,
    pub node: Node<'d, 'd>,
}

/// Placeholders among the direct children of a shape tree.
pub fn placeholders<'d>(tree: Node<'d, 'd>) -> Vec<Ph<'d>> {
    xml::children(tree, "sp")
        .filter_map(|sp| {
            let ph = xml::child(sp, "nvSpPr").and_then(|n| xml::child(n, "nvPr")).and_then(|n| xml::child(n, "ph"))?;
            Some(Ph { kind: xml::attr(ph, "type").unwrap_or("obj"), idx: xml::attr(ph, "idx"), node: sp })
        })
        .collect()
}

/// Placeholders that fill the same role share a class.
fn class(kind: &str) -> &'static str {
    match kind {
        "title" | "ctrTitle" => "title",
        "dt" => "dt",
        "ftr" => "ftr",
        "sldNum" => "sldNum",
        _ => "body",
    }
}

fn find_ph<'x, 'd>(list: &'x [Ph<'d>], kind: &str, idx: Option<&str>) -> Option<&'x Ph<'d>> {
    if let Some(i) = idx.filter(|i| *i != "0") {
        if let Some(p) = list.iter().find(|p| p.idx == Some(i)) {
            return Some(p);
        }
    }
    list.iter().find(|p| p.kind == kind).or_else(|| list.iter().find(|p| class(p.kind) == class(kind)))
}

/// What differs between the master, a layout and a slide when their shape
/// trees are walked.
pub struct Part<'t, 'd> {
    pub rels: &'t Rels,
    pub layout_phs: &'t [Ph<'d>],
    pub master_phs: &'t [Ph<'d>],
}

/// Text styles shared by every shape of a slide.
pub struct Styles {
    pub default: LstStyle,
    pub title: LstStyle,
    pub body: LstStyle,
    pub other: LstStyle,
}

/// A candidate for the slide's name.
#[derive(Debug, Clone)]
pub struct TitleCandidate {
    pub is_title: bool,
    pub px: f64,
    pub text: String,
}

/// One shape and what it inherits from.
struct ShapeCtx<'d> {
    sp: Node<'d, 'd>,
    /// The shape and its placeholders, lowest priority first.
    chain: Vec<Node<'d, 'd>>,
    /// The `ph` type, when the shape is a placeholder.
    ph_kind: Option<&'d str>,
    cnv: Option<Node<'d, 'd>>,
    xf: Xfrm,
}

pub struct Walker<'w, 'p> {
    pub deck: &'w mut Deck<'p>,
    pub pal: &'w Palette,
    pub styles: &'w Styles,
    /// The slide's own tree is being walked (not a layout or master).
    pub on_slide: bool,
    pub label: String,
    order: u32,
    count: usize,
    capped: bool,
    /// Shape-tree levels being walked right now (bounded by MAX_WALK_NEST).
    nest: usize,
    pub titles: Vec<TitleCandidate>,
    pub links: Vec<(Id, Link)>,
    /// Links that act when the pointer is over the object.
    pub hovers: Vec<(Id, Link)>,
    pub shape_ids: HashMap<u32, Vec<Id>>,
}

impl<'w, 'p> Walker<'w, 'p> {
    pub fn new(deck: &'w mut Deck<'p>, pal: &'w Palette, styles: &'w Styles, label: String) -> Self {
        Walker { deck, pal, styles, on_slide: false, label, order: 0, count: 0, capped: false, nest: 0, titles: Vec::new(), links: Vec::new(), hovers: Vec::new(), shape_ids: HashMap::new() }
    }

    fn note(&mut self, text: impl AsRef<str>) {
        let line = format!("{}: {}", self.label, text.as_ref());
        self.deck.notes.add(line);
    }

    fn locale(&self) -> &str {
        &self.deck.locale
    }

    /// Walk the children of a shape tree or group.
    pub fn walk(&mut self, tree: Node, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) {
        if self.nest >= MAX_WALK_NEST {
            self.note("shapes nested too deeply were skipped.");
            return;
        }
        self.nest += 1;
        self.walk_level(tree, part, space, depth, out);
        self.nest -= 1;
    }

    fn walk_level(&mut self, tree: Node, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) {
        for el in tree.children().filter(|c| c.is_element()) {
            if self.count >= MAX_BLOCKS {
                if !self.capped {
                    self.capped = true;
                    self.note(format!("only the first {MAX_BLOCKS} objects were imported."));
                }
                return;
            }
            let before = out.len();
            let spid = self.element(el, part, space, depth, out);
            if let (true, Some(id)) = (self.on_slide, spid) {
                let ids: Vec<Id> = out[before..].iter().map(|b| b.base.id.clone()).collect();
                if !ids.is_empty() {
                    self.shape_ids.entry(id).or_default().extend(ids);
                }
            }
        }
    }

    /// Convert one tree element; the `cNvPr` id it carries.
    fn element(&mut self, el: Node, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) -> Option<u32> {
        let id_of = |nv: &str| xml::child(el, nv).and_then(|n| xml::child(n, "cNvPr")).and_then(|n| xml::num(n, "id")).map(|v| v as u32);
        match el.tag_name().name() {
            "sp" => {
                self.sp(el, part, space, out);
                id_of("nvSpPr")
            }
            "cxnSp" => {
                self.connector(el, part, space, out);
                id_of("nvCxnSpPr")
            }
            "pic" => {
                self.pic(el, part, space, out);
                id_of("nvPicPr")
            }
            "grpSp" => {
                self.group(el, part, space, depth, out);
                id_of("nvGrpSpPr")
            }
            "graphicFrame" => {
                self.graphic_frame(el, part, space, depth, out);
                id_of("nvGraphicFramePr")
            }
            "AlternateContent" => {
                // The fallback is the plain-PowerPoint form; the choice may
                // need extensions this importer does not know.
                if let Some(branch) = xml::child(el, "Fallback").or_else(|| xml::child(el, "Choice")) {
                    self.walk(branch, part, space, depth, out);
                }
                None
            }
            _ => None,
        }
    }

    /// Give a finished block its stacking order, name, visibility and the
    /// click link on its `cNvPr`.
    fn finish(&mut self, mut block: Block, cnv: Option<Node>, rot: f64, part: &Part) -> Block {
        self.order += 1;
        block.base.layer_order = self.order.min(MAX_BLOCKS as u32);
        block.base.rotation = rot;
        self.count += 1;
        if let Some(c) = cnv {
            if let Some(name) = xml::attr(c, "name").map(str::trim).filter(|n| !n.is_empty()) {
                block.base.name = Some(name.chars().take(255).collect());
            }
            if xml::flag(c, "hidden") == Some(true) {
                block.base.visible = false;
            }
            if let Some(l) = xml::child(c, "hlinkClick").and_then(|h| link_of(h, part.rels)) {
                self.links.push((block.base.id.clone(), l));
            }
            if let Some(l) = xml::child(c, "hlinkHover").and_then(|h| link_of(h, part.rels)) {
                self.hovers.push((block.base.id.clone(), l));
            }
        }
        block
    }

    // -- p:sp ---------------------------------------------------------------

    fn sp(&mut self, sp: Node, part: &Part, space: &Space, out: &mut Vec<Block>) {
        let nv = xml::child(sp, "nvSpPr");
        let cnv = nv.and_then(|n| xml::child(n, "cNvPr"));
        let ph = nv.and_then(|n| xml::child(n, "nvPr")).and_then(|n| xml::child(n, "ph"));
        if ph.is_some() && !self.on_slide {
            // Placeholders on a layout or master only supply defaults.
            return;
        }
        let ph_kind = ph.map(|p| xml::attr(p, "type").unwrap_or("obj"));
        let layout_ph = ph.and_then(|p| find_ph(part.layout_phs, ph_kind.unwrap_or("obj"), xml::attr(p, "idx"))).copied();
        // Google Slides marks a placeholder it has cut loose from the layout with
        // this index. With nothing on the layout, it inherits no master box's
        // size or highlight either.
        let detached = layout_ph.is_none() && ph.and_then(|p| xml::attr(p, "idx")) == Some("4294967295");
        let master_ph = ph.filter(|_| !detached).and_then(|_| find_ph(part.master_phs, layout_ph.map_or(ph_kind.unwrap_or("obj"), |l| l.kind), None)).copied();
        let mut chain = Vec::new();
        chain.extend(master_ph.map(|p| p.node));
        chain.extend(layout_ph.map(|p| p.node));
        chain.push(sp);

        let Some(xf) = chain.iter().rev().find_map(|n| sp_pr(*n).and_then(|s| xml::child(s, "xfrm")).and_then(Xfrm::read)) else {
            if xml::child(sp, "txBody").is_some_and(|t| !xml::text_of(t).trim().is_empty()) {
                self.note("a text placeholder with no position was skipped.");
            }
            return;
        };
        let mut ctx = ShapeCtx { sp, chain, ph_kind, cnv, xf };

        let prst = ctx.chain.iter().rev().find_map(|n| sp_pr(*n).and_then(|s| xml::child(s, "prstGeom")).and_then(|g| xml::attr(g, "prst"))).map(str::to_owned);
        let custom = prst.is_none() && sp_pr(sp).is_some_and(|s| xml::child(s, "custGeom").is_some());
        let (fill, line) = self.fill_and_line(&ctx);
        // A filled rectangle whose text can ride inside it: kept until the text is converted.
        let mut backing = None;
        let has_text = xml::child(sp, "txBody").is_some_and(|t| !xml::text_of(t).trim().is_empty());

        if prst.as_deref().is_some_and(geom::is_line) && !has_text {
            self.line_block(&ctx.xf, space, &line, cnv, part, out);
            return;
        }
        let visible = fill.as_ref().is_some_and(|f| *f != Paint::Nothing) || line.paint.as_ref().is_some_and(|p| *p != Paint::Nothing);
        // Outlines the course has no shape for are drawn as vectors, when a
        // flat colour is all the fill needs.
        let flat = fill.as_ref().is_none_or(|f| *f == Paint::Nothing || paint::flat_color(f).is_some() && matches!(f, Paint::Solid(_)));
        let size = space.len(ctx.xf.cx, ctx.xf.cy);
        let corners = prst.as_deref().filter(|_| flat && visible).and_then(|p| geom::polygon(p, self.adjust(&ctx), size.0, size.1));
        if let Some(corners) = corners {
            let (x, y) = space.point(ctx.xf.x, ctx.xf.y);
            let (w, h) = (size.0.max(1.0), size.1.max(1.0));
            let css = |p: Option<&Paint>| p.and_then(paint::flat_color).map_or_else(|| "none".to_owned(), |c| c.css());
            let width = line.paint.as_ref().filter(|p| **p != Paint::Nothing).map_or(0.0, |_| (line.width.unwrap_or(9_525.0) * space.len(1.0, 0.0).0).max(1.0));
            let points = corners.iter().map(|(px, py)| format!("{px:.1},{py:.1}")).collect::<Vec<_>>().join(" ");
            let markup = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.1} {h:.1}\" overflow=\"visible\"><polygon points=\"{points}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{width:.1}\"/></svg>",
                css(fill.as_ref()),
                if width > 0.0 { css(line.paint.as_ref()) } else { "none".to_owned() },
            );
            let kind = BlockKind::Svg { src: String::new(), markup: Some(markup) };
            let mut block = Block::new(Position { x, y }, Size { width: w, height: h }, kind);
            block.base.flip_h = ctx.xf.flip_h;
            block.base.flip_v = ctx.xf.flip_v;
            let block = self.finish(block, cnv, ctx.xf.rot, part);
            out.push(block);
        } else if let Some(markup) = self.preset_markup(&ctx, prst.as_deref(), size, fill.as_ref().filter(|_| flat && visible), &line, *space) {
            let (x, y) = space.point(ctx.xf.x, ctx.xf.y);
            let kind = BlockKind::Svg { src: String::new(), markup: Some(markup) };
            let mut block = Block::new(Position { x, y }, Size { width: size.0.max(1.0), height: size.1.max(1.0) }, kind);
            block.base.flip_h = ctx.xf.flip_h;
            block.base.flip_v = ctx.xf.flip_v;
            let block = self.finish(block, cnv, ctx.xf.rot, part);
            out.push(block);
        } else if visible {
            let (w, h) = size;
            let plan = geom::plan(prst.as_deref().unwrap_or("rect"), self.adjust(&ctx), w, h);
            if custom {
                self.note("a freeform shape was drawn as a rectangle.");
            } else if plan.approximated {
                self.note(format!("a \"{}\" shape was drawn as {}.", prst.as_deref().unwrap_or("?"), approximation(&plan)));
            }
            if line.arrows {
                self.note("line arrowheads were dropped.");
            }
            let shadow = ctx.chain.iter().rev().find_map(|n| sp_pr(*n).and_then(|s| xml::child(s, "effectLst"))).and_then(|e| paint::read_shadow(e, self.pal, space.len(1.0, 0.0).0));
            let block = self.shape_block(&ctx.xf, space, plan, fill.as_ref(), &line, shadow, part);
            // PowerPoint's box with words in it is one object; a flipped or
            // turned one, or one with its own text frame, needs two.
            let one = has_text && plan.kind == ShapeKind::Rectangle && plan.turn == 0.0 && !plan.mirror && !ctx.xf.flip_h && !ctx.xf.flip_v && xml::child(sp, "txXfrm").is_none();
            if one {
                backing = Some(block);
            } else {
                let block = self.finish(block, cnv, rotation(&ctx.xf, plan), part);
                out.push(block);
            }
        }
        if has_text {
            // SmartArt drawings place a shape's text in a frame of its own.
            if let Some(t) = xml::child(sp, "txXfrm").and_then(Xfrm::read) {
                ctx.xf = t;
            }
            self.text_for(&ctx, space, part, backing, out);
        }
    }

    /// A preset the course has no shape of its own for, drawn as vectors.
    /// `fill` is `None` when vectors cannot show it (a picture or gradient).
    fn preset_markup(&self, ctx: &ShapeCtx, prst: Option<&str>, size: (f64, f64), fill: Option<&Paint>, line: &Line, space: Space) -> Option<String> {
        let (name, fill) = (prst?, fill?);
        if !geom::plan(name, self.adjust(ctx), size.0, size.1).approximated {
            return None;
        }
        let guides = ctx.chain.iter().rev().find_map(|n| xml::child(*n, "spPr").and_then(|s| xml::child(s, "prstGeom")));
        let adjust: Vec<(&str, f64)> = guides
            .and_then(|g| xml::child(g, "avLst"))
            .map(|l| l.children().filter_map(|gd| Some((xml::attr(gd, "name")?, xml::attr(gd, "fmla")?.strip_prefix("val ")?.trim().parse().ok()?))).collect())
            .unwrap_or_default();
        let css = |p: &Paint| paint::flat_color(p).map(|c| c.css());
        let colour = line.paint.as_ref().filter(|p| **p != Paint::Nothing).and_then(css);
        let width = (line.width.unwrap_or(9_525.0) * space.len(1.0, 0.0).0).max(1.0);
        scormcraft_shapes::svg(name, &adjust, size.0.max(1.0), size.1.max(1.0), css(fill).as_deref(), colour.as_deref().map(|c| (c, width)))
    }

    /// The first adjust value of the shape's own preset geometry.
    fn adjust(&self, ctx: &ShapeCtx) -> Option<f64> {
        let g = ctx.chain.iter().rev().find_map(|n| xml::child(*n, "spPr").and_then(|s| xml::child(s, "prstGeom")))?;
        let gd = xml::child(g, "avLst").and_then(|l| xml::child(l, "gd"))?;
        xml::attr(gd, "fmla")?.strip_prefix("val ")?.trim().parse().ok()
    }

    /// The shape's fill and outline after inheritance and `p:style`.
    fn fill_and_line(&self, ctx: &ShapeCtx) -> (Option<Paint>, Line) {
        let (style_fill, style_line) = xml::child(ctx.sp, "style").map(|s| paint::style_defaults(s, self.pal)).unwrap_or_default();
        let fill = ctx.chain.iter().rev().find_map(|n| xml::child(*n, "spPr").and_then(|s| paint::read_fill(s, self.pal, None))).or(style_fill);
        let mut lines = vec![style_line];
        lines.extend(ctx.chain.iter().filter_map(|n| xml::child(*n, "spPr").and_then(|s| xml::child(s, "ln"))).map(|ln| paint::read_line(ln, self.pal, None)));
        (fill, paint::merge_lines(&lines))
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_block(&mut self, xf: &Xfrm, space: &Space, plan: Plan, fill: Option<&Paint>, line: &Line, shadow: Option<scormcraft_core::schema::Shadow>, part: &Part) -> Block {
        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        let (pos, size) = boxed(x, y, w, h, plan.turn);
        let color = fill.and_then(paint::flat_color);
        let kind = BlockKind::Shape { shape: plan.kind, icon_id: None, color: color.and_then(|c| Color::try_from(c.css()).ok()) };
        let mut block = Block::new(pos, size, kind);
        block.base.flip_h = xf.flip_h ^ plan.mirror;
        block.base.flip_v = xf.flip_v;
        block.base.fill = Some(match (fill, color) {
            (Some(Paint::Nothing) | None, _) => Color::hex("transparent"),
            (_, Some(c)) => Color::try_from(c.css()).unwrap_or_else(|_| Color::hex("transparent")),
            (Some(Paint::Picture(_)), None) => Color::hex("transparent"),
            _ => Color::hex("transparent"),
        });
        match fill {
            Some(g @ Paint::Gradient { .. }) => block.base.background = paint::gradient_fill(g),
            Some(Paint::Picture(rid)) => {
                if let Some(src) = self.embed(part.rels, rid) {
                    block.base.background = Some(Fill::Image { src, fit: ImageFit::Fill, position: "center".into() });
                }
            }
            Some(Paint::Pattern(_)) => self.note("a pattern fill was replaced by its foreground colour."),
            _ => {}
        }
        let k = space.len(1.0, 0.0).0;
        block.base.border = paint::border(line, k, plan.radius);
        block.base.shadow = shadow;
        if plan.radius > 0.0 && block.base.border.is_none() {
            block.base.border = Some(scormcraft_core::schema::Border { width: 0.0, radius: plan.radius, ..Default::default() });
        }
        block
    }

    // -- text ---------------------------------------------------------------

    fn style_stack(&self, ctx: &ShapeCtx) -> Vec<LstStyle> {
        let pal = self.pal;
        let mut stack = vec![self.styles.default.clone()];
        stack.push(match ctx.ph_kind.map(class) {
            Some("title") => self.styles.title.clone(),
            Some("body") => self.styles.body.clone(),
            _ => self.styles.other.clone(),
        });
        if let Some(c) = xml::child(ctx.sp, "style").and_then(|s| xml::child(s, "fontRef")).and_then(|f| pal.color_in(f, None)) {
            stack.push(LstStyle::of_run(RProps { color: Some(c), ..RProps::default() }));
        }
        for n in &ctx.chain {
            stack.push(LstStyle::read(lst_style(*n), pal));
        }
        stack
    }

    /// The shape's text; inside `backing`, the shape itself, when it is one
    /// block's worth.
    fn text_for(&mut self, ctx: &ShapeCtx, space: &Space, part: &Part, mut backing: Option<Block>, out: &mut Vec<Block>) {
        let Some(txbody) = xml::child(ctx.sp, "txBody") else {
            if let Some(b) = backing {
                let b = self.finish(b, ctx.cnv, ctx.xf.rot, part);
                out.push(b);
            }
            return;
        };
        let stack = self.style_stack(ctx);
        let body_nodes: Vec<Node> = ctx.chain.iter().filter_map(|n| xml::child(*n, "txBody").and_then(|t| xml::child(t, "bodyPr"))).collect();
        let body = BodyProps::merge(&body_nodes);
        if body.vertical_text {
            self.note("vertical text is shown horizontally.");
        }
        let Some(t) = self.convert_text(txbody, &stack, &body, part.rels) else {
            if let Some(b) = backing {
                let b = self.finish(b, ctx.cnv, ctx.xf.rot, part);
                out.push(b);
            }
            return;
        };
        if self.on_slide {
            let first = t.plain.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_owned();
            self.titles.push(TitleCandidate { is_title: ctx.ph_kind.is_some_and(|k| class(k) == "title"), px: t.max_px, text: first });
        }
        let (pos, size) = text_box(&ctx.xf, space, &body);
        let jump = t.jump.clone();
        let mut blocks = self.text_blocks(t, pos, size, ctx.xf.rot);
        if let Some(mut shape) = backing.take() {
            match blocks.as_mut_slice() {
                [text] => {
                    let (l, top) = space.len(body.insets[0], body.insets[1]);
                    let (r, bottom) = space.len(body.insets[2], body.insets[3]);
                    if let BlockKind::Text { style, .. } = &mut text.kind {
                        style.inset = Some(Sides { top, right: r, bottom, left: l });
                    }
                    let kind = text.kind.clone();
                    shape.kind = kind;
                    *text = shape;
                }
                // Too long for one block: the box stays behind its parts.
                _ => {
                    let b = self.finish(shape, ctx.cnv, ctx.xf.rot, part);
                    out.push(b);
                }
            }
        }
        let mut first = true;
        for b in blocks {
            let b = self.finish(b, if first { ctx.cnv } else { None }, ctx.xf.rot, part);
            if first {
                if let Some(j) = jump.clone() {
                    self.links.push((b.base.id.clone(), j));
                }
                first = false;
            }
            out.push(b);
        }
    }

    /// Run the text conversion, re-labelling its notes with the slide.
    fn convert_text(&mut self, txbody: Node, stack: &[LstStyle], body: &BodyProps, rels: &Rels) -> Option<TextBody> {
        let env = TextEnv { pal: self.pal, rels, px_per_pt: self.deck.px_per_pt };
        let mut local = Notes::default();
        let t = text::convert(txbody, stack, body, &env, &mut local);
        for n in local.into_vec() {
            self.note(n);
        }
        (!t.plain.trim().is_empty()).then_some(t)
    }

    /// Text blocks for a converted body: one, or several when the markup is
    /// longer than a block holds.
    fn text_blocks(&mut self, t: TextBody, pos: Position, size: Size, rot: f64) -> Vec<Block> {
        let mut chunks: Vec<(String, usize)> = Vec::new();
        for unit in t.units {
            let unit = if unit.chars().count() > MAX_TEXT_CHARS {
                self.note("a very long paragraph was cut short.");
                let plain: String = text::escape(&t.plain).chars().take(MAX_TEXT_CHARS - 20).collect();
                format!("<p>{}</p>", plain.replace('\n', " "))
            } else {
                unit
            };
            let n = unit.chars().count();
            match chunks.last_mut() {
                Some((html, len)) if *len + n <= MAX_TEXT_CHARS => {
                    html.push_str(&unit);
                    *len += n;
                }
                _ => chunks.push((unit, n)),
            }
        }
        if rot != 0.0 && chunks.len() > 1 {
            self.note("a long rotated text box was cut to its first part.");
            chunks.truncate(1);
        }
        let total: usize = chunks.iter().map(|c| c.1).sum::<usize>().max(1);
        let locale = self.locale().to_owned();
        let mut y = pos.y;
        let many = chunks.len() > 1;
        chunks
            .into_iter()
            .map(|(html, len)| {
                let h = if many { (size.height * len as f64 / total as f64).max(10.0) } else { size.height };
                let kind = BlockKind::Text { content: loc(&locale, html), style: t.style.clone() };
                let b = Block::new(Position { x: pos.x, y }, Size { width: size.width, height: h }, kind);
                y += h;
                b
            })
            .collect()
    }

    // -- lines --------------------------------------------------------------

    fn connector(&mut self, cx: Node, part: &Part, space: &Space, out: &mut Vec<Block>) {
        let cnv = xml::child(cx, "nvCxnSpPr").and_then(|n| xml::child(n, "cNvPr"));
        let sppr = xml::child(cx, "spPr");
        let Some(xf) = sppr.and_then(|s| xml::child(s, "xfrm")).and_then(Xfrm::read) else { return };
        let (_, style_line) = xml::child(cx, "style").map(|s| paint::style_defaults(s, self.pal)).unwrap_or_default();
        let own = sppr.and_then(|s| xml::child(s, "ln")).map(|ln| paint::read_line(ln, self.pal, None)).unwrap_or_default();
        let line = paint::merge_lines(&[style_line, own]);
        self.line_block(&xf, space, &line, cnv, part, out);
    }

    fn line_block(&mut self, xf: &Xfrm, space: &Space, line: &Line, cnv: Option<Node>, part: &Part, out: &mut Vec<Block>) {
        let Some(color) = line.paint.as_ref().and_then(paint::flat_color) else { return };
        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        // Start and end of the line in its box, honouring the flips.
        let (x0, x1) = if xf.flip_h { (x + w, x) } else { (x, x + w) };
        let (y0, y1) = if xf.flip_v { (y + h, y) } else { (y, y + h) };
        let (mx, my) = (x + w / 2.0, y + h / 2.0);
        let (sin, cos) = xf.rot.to_radians().sin_cos();
        let turn = |px: f64, py: f64| (mx + (px - mx) * cos - (py - my) * sin, my + (px - mx) * sin + (py - my) * cos);
        let (a, b) = (turn(x0, y0), turn(x1, y1));
        let length = (b.0 - a.0).hypot(b.1 - a.1).max(1.0);
        let angle = geom::normalize_degrees((b.1 - a.1).atan2(b.0 - a.0).to_degrees());
        let width = (line.width.unwrap_or(9_525.0) * space.len(1.0, 0.0).0).max(1.0);
        let dashed = line.dash.filter(|d| *d != BorderStyle::Solid);
        if dashed.is_some() || line.arrows {
            // A bar can't be dashed or pointed, so these are drawn as vectors.
            let head = (width * 4.0).max(8.0);
            let pad = head.max(width);
            let origin = Position { x: a.0.min(b.0) - pad, y: a.1.min(b.1) - pad };
            let size = Size { width: (b.0 - a.0).abs() + 2.0 * pad, height: (b.1 - a.1).abs() + 2.0 * pad };
            let markup = line_svg((a.0 - origin.x, a.1 - origin.y), (b.0 - origin.x, b.1 - origin.y), &size, width, &color.css(), dashed, (line.head, line.tail), head);
            let kind = BlockKind::Svg { src: String::new(), markup: Some(markup) };
            let block = self.finish(Block::new(origin, size, kind), cnv, 0.0, part);
            out.push(block);
            return;
        }
        let thin = width <= 2.0;
        let height = if thin { 2.0 } else { width };
        let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let c = Color::try_from(color.css()).unwrap_or_else(|_| Color::hex("#000000"));
        let kind = BlockKind::Shape { shape: if thin { ShapeKind::Line } else { ShapeKind::Rectangle }, icon_id: None, color: Some(c.clone()) };
        let mut block = Block::new(Position { x: cx - length / 2.0, y: cy - height / 2.0 }, Size { width: length, height }, kind);
        block.base.fill = Some(c);
        let block = self.finish(block, cnv, angle, part);
        out.push(block);
    }

    // -- pictures and media ---------------------------------------------------

    /// Register the package file behind a relationship id; its placeholder.
    fn embed(&mut self, rels: &Rels, rid: &str) -> Option<String> {
        let path = rels.path(rid)?;
        self.deck.intern(&path)
    }

    fn pic(&mut self, pic: Node, part: &Part, space: &Space, out: &mut Vec<Block>) {
        let nv = xml::child(pic, "nvPicPr");
        let cnv = nv.and_then(|n| xml::child(n, "cNvPr"));
        let nvpr = nv.and_then(|n| xml::child(n, "nvPr"));
        let ph = nvpr.and_then(|n| xml::child(n, "ph"));
        if ph.is_some() && !self.on_slide {
            return;
        }
        let mut chain = Vec::new();
        if let Some(p) = ph {
            let kind = xml::attr(p, "type").unwrap_or("obj");
            let layout = find_ph(part.layout_phs, kind, xml::attr(p, "idx"));
            let master = find_ph(part.master_phs, layout.map_or(kind, |l| l.kind), None);
            chain.extend(master.map(|p| p.node));
            chain.extend(layout.map(|p| p.node));
        }
        chain.push(pic);
        let sppr = xml::child(pic, "spPr");
        let Some(xf) = chain.iter().rev().find_map(|n| xml::child(*n, "spPr").and_then(|s| xml::child(s, "xfrm")).and_then(Xfrm::read)) else { return };
        let alt = cnv.and_then(|c| xml::attr(c, "descr")).unwrap_or("").trim().to_owned();
        let blip = xml::child(pic, "blipFill").and_then(|b| xml::child(b, "blip"));

        // Audio and video carry their file on the picture's `nvPr`.
        if let Some(media) = nvpr.and_then(|n| media_target(n, part.rels)) {
            if self.media_block(media, &xf, space, cnv, part, out) {
                return;
            }
        }

        let Some(rid) = blip.and_then(|b| xml::rattr(b, "embed")) else { return };
        let Some(path) = part.rels.path(rid) else {
            self.note("a picture refers to a file that is not in the deck.");
            return;
        };
        if matches!(extension(&path).as_str(), "emf" | "wmf" | "tif" | "tiff" | "wdp") {
            self.note(format!("a {} picture was skipped; browsers cannot show that format.", extension(&path).to_uppercase()));
            return;
        }
        let Some(src) = self.deck.intern(&path) else {
            self.note("a picture refers to a file that is not in the deck.");
            return;
        };
        let Ok(src) = MediaSrc::try_from(src) else { return };

        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        let (mut pos, mut size) = boxed(x, y, w, h, 0.0);
        let mut clip = geometry_clip(sppr, w, h);
        let mut image_crop = None;
        if let Some((l, t, r, b)) = xml::child(pic, "blipFill").and_then(|f| xml::child(f, "srcRect")).map(crop) {
            if l + t + r + b > 0.0 {
                if xf.rot != 0.0 || xf.flip_h || xf.flip_v {
                    // Grown to the whole picture, the block would turn about
                    // the wrong centre: it keeps its frame and the picture
                    // is cropped inside it, which turns and flips with it.
                    image_crop = inner_crop((l, t, r, b));
                } else if let Some((p, s, c)) = cropped(pos, size, (l, t, r, b)) {
                    (pos, size, clip) = (p, s, Some(c));
                }
            }
        }
        let kind = BlockKind::Image { src, alt: loc(self.locale(), alt.chars().take(1000).collect::<String>()), fit: ImageBlockFit::Fill, filter: None, crop: image_crop };
        let mut block = Block::new(pos, size, kind);
        block.base.flip_h = xf.flip_h;
        block.base.flip_v = xf.flip_v;
        block.base.clip = clip;
        block.base.opacity = blip.and_then(|b| xml::child(b, "alphaModFix")).and_then(|a| xml::num(a, "amt")).map_or(1.0, |v| (v / 100_000.0).clamp(0.0, 1.0));
        let line = sppr.and_then(|s| xml::child(s, "ln")).map(|ln| paint::read_line(ln, self.pal, None)).unwrap_or_default();
        block.base.border = paint::border(&line, space.len(1.0, 0.0).0, 0.0);
        let block = self.finish(block, cnv, xf.rot, part);
        out.push(block);
    }

    /// An audio or video block. False when the media could not be used and
    /// the poster picture should stand in.
    fn media_block(&mut self, media: MediaTarget, xf: &Xfrm, space: &Space, cnv: Option<Node>, part: &Part, out: &mut Vec<Block>) -> bool {
        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        let (pos, size) = boxed(x, y, w, h, 0.0);
        let (src, provider) = match &media.target {
            MediaRef::Internal(path) => {
                let Some(p) = self.deck.intern(path) else {
                    self.note("a media file is missing from the deck; its poster picture was kept.");
                    return false;
                };
                if !matches!(extension(path).as_str(), "mp4" | "m4v" | "webm" | "ogv" | "mov" | "mp3" | "wav" | "ogg" | "oga" | "m4a" | "aac") {
                    self.note(format!("a .{} media file was imported but most browsers cannot play it.", extension(path)));
                }
                (p, VideoProvider::SelfHosted)
            }
            MediaRef::Url(u) if u.starts_with("https://") => {
                let lower = u.to_ascii_lowercase();
                let provider = if lower.contains("youtube.com") || lower.contains("youtu.be") {
                    VideoProvider::Youtube
                } else if lower.contains("vimeo.com") {
                    VideoProvider::Vimeo
                } else {
                    VideoProvider::SelfHosted
                };
                (u.clone(), provider)
            }
            MediaRef::Url(_) => {
                self.note("a linked media file was skipped; only https links are kept.");
                return false;
            }
        };
        let Ok(src) = MediaSrc::try_from(src) else { return false };
        let kind = if media.audio {
            BlockKind::Audio { src, autoplay: false, voiceover: None, captions: None, show_on_canvas: Some(true) }
        } else {
            BlockKind::Video { src, provider, autoplay: false, captions: None, chapters: Vec::new(), trim_start_ms: None, trim_end_ms: None }
        };
        let block = Block::new(pos, size, kind);
        let block = self.finish(block, cnv, xf.rot, part);
        out.push(block);
        true
    }

    // -- groups -------------------------------------------------------------

    fn group(&mut self, g: Node, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) {
        let Some(xf) = xml::child(g, "grpSpPr").and_then(|p| xml::child(p, "xfrm")).and_then(Xfrm::read) else {
            // No transform: the children are in slide space already.
            self.walk(g, part, space, depth, out);
            return;
        };
        let cnv = xml::child(g, "nvGrpSpPr").and_then(|n| xml::child(n, "cNvPr"));
        if depth >= MAX_GROUP_NEST {
            if xf.rot != 0.0 {
                self.note("a rotated group inside nested groups was flattened without its rotation.");
            }
            self.walk(g, part, &space.group(&xf, false), depth + 1, out);
            return;
        }
        let inner = space.group(&xf, true);
        let mut children = Vec::new();
        self.walk(g, part, &inner, depth + 1, &mut children);
        if children.is_empty() {
            return;
        }
        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        let (pos, size) = boxed(x, y, w, h, 0.0);
        let mut block = Block::new(pos, size, BlockKind::Group { children });
        block.base.flip_h = xf.flip_h;
        block.base.flip_v = xf.flip_v;
        let block = self.finish(block, cnv, xf.rot, part);
        out.push(block);
    }

    // -- tables, charts and other frames --------------------------------------

    fn graphic_frame(&mut self, gf: Node, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) {
        let cnv = xml::child(gf, "nvGraphicFramePr").and_then(|n| xml::child(n, "cNvPr"));
        let Some(xf) = xml::child(gf, "xfrm").and_then(Xfrm::read) else { return };
        let Some(data) = xml::find(gf, "graphicData") else { return };
        let uri = xml::attr(data, "uri").unwrap_or("");
        let (x, y) = space.point(xf.x, xf.y);
        let (w, h) = space.len(xf.cx, xf.cy);
        let (pos, size) = boxed(x, y, w, h, 0.0);
        if let Some(tbl) = xml::child(data, "tbl") {
            if self.table(tbl, &xf, cnv, part, space, depth, out) {
                return;
            }
            let (html, plain_len) = self.table_html(tbl);
            if plain_len == 0 {
                return;
            }
            self.note("a large table was imported as lines of text.");
            let style = scormcraft_core::schema::TextStyle {
                font_size: (14.0 * self.deck.px_per_pt).max(8.0),
                color: Color::try_from(self.pal.text_color().css()).unwrap_or_else(|_| Color::hex("#000000")),
                ..Default::default()
            };
            let kind = BlockKind::Text { content: loc(self.locale(), html), style };
            let block = self.finish(Block::new(pos, size, kind), cnv, 0.0, part);
            out.push(block);
        } else if uri.contains("chart") {
            let path = xml::child(data, "chart").and_then(|c| xml::rattr(c, "id")).and_then(|id| part.rels.path(id));
            let ink = self.pal.text_color().css();
            let markup = path.and_then(|p| self.deck.chart(&p, self.pal)).map(|c| crate::chart::draw(&c, size.width, size.height, &ink));
            // A chart with too much in it to fit a block falls through to the placeholder.
            if let Some(markup) = markup.filter(|m| m.len() <= MAX_BLOCK_BLOB) {
                self.note("a chart was redrawn from its data; check it against the original.");
                let kind = BlockKind::Svg { src: String::new(), markup: Some(markup) };
                let block = self.finish(Block::new(pos, size, kind), cnv, 0.0, part);
                out.push(block);
                return;
            }
            let title = xml::child(data, "chart").and_then(|c| xml::rattr(c, "id")).and_then(|id| part.rels.path(id)).and_then(|p| self.deck.chart_title(&p));
            self.note(match &title {
                Some(t) => format!("the chart \"{}\" was not imported; rebuild it in SCORMCraft.", t.chars().take(60).collect::<String>()),
                None => "a chart was not imported; rebuild it in SCORMCraft.".into(),
            });
            let caption = text::escape(&format!("[Chart: {}]", title.as_deref().unwrap_or("not imported")));
            let style = scormcraft_core::schema::TextStyle { font_size: 16.0, color: Color::hex("#666666"), font_style: scormcraft_core::schema::FontStyle::Italic, ..Default::default() };
            let kind = BlockKind::Text { content: loc(self.locale(), format!("<p>{caption}</p>")), style };
            let block = self.finish(Block::new(pos, size, kind), cnv, 0.0, part);
            out.push(block);
        } else if uri.contains("diagram") {
            if !self.diagram(data, &xf, cnv, part, space, depth, out) {
                self.note("a SmartArt graphic has no saved drawing and was not imported.");
            }
        } else {
            self.note("an embedded object was not imported.");
        }
    }

    /// SmartArt, from the drawing PowerPoint saves beside its data: ordinary
    /// shapes, in the frame's own coordinates. False when there is none.
    #[allow(clippy::too_many_arguments)]
    fn diagram(&mut self, data: Node, xf: &Xfrm, cnv: Option<Node>, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) -> bool {
        let pkg = self.deck.pkg;
        let read = |path: &str| pkg.get(path).map(xml::decode);
        let Some(model) = xml::find(data, "relIds").and_then(|r| xml::rattr(r, "dm")).and_then(|id| part.rels.path(id)).and_then(|p| read(&p)) else { return false };
        let Ok(model) = xml::parse(&model) else { return false };
        let Some(path) = xml::find(model.root_element(), "dataModelExt").and_then(|e| xml::attr(e, "relId")).and_then(|id| part.rels.path(id)) else { return false };
        let Some(drawing) = read(&path) else { return false };
        let Ok(drawing) = xml::parse(&drawing) else { return false };
        let Some(tree) = xml::find(drawing.root_element(), "spTree") else { return false };

        let rels = Rels::load(pkg, &path);
        let inside = Part { rels: &rels, layout_phs: &[], master_phs: &[] };
        let frame = Xfrm { child: Some((0.0, 0.0, xf.cx, xf.cy)), ..*xf };
        let nested = depth < MAX_GROUP_NEST;
        let inner = space.group(&frame, nested);
        // Its words are part of a graphic: never the slide's title, and its
        // shape ids mean nothing to the slide's animations.
        let on_slide = std::mem::replace(&mut self.on_slide, false);
        let mut children = Vec::new();
        self.walk(tree, &inside, &inner, depth + 1, &mut children);
        self.on_slide = on_slide;
        if children.is_empty() {
            return false;
        }
        if nested {
            let (x, y) = space.point(xf.x, xf.y);
            let (w, h) = space.len(xf.cx, xf.cy);
            let (pos, size) = boxed(x, y, w, h, 0.0);
            let block = self.finish(Block::new(pos, size, BlockKind::Group { children }), cnv, 0.0, part);
            out.push(block);
        } else {
            out.append(&mut children);
        }
        true
    }

    /// A table as one paragraph per row, cells separated by a bar.
    fn table_html(&self, tbl: Node) -> (String, usize) {
        let header = xml::child(tbl, "tblPr").and_then(|p| xml::flag(p, "firstRow")).unwrap_or(false);
        let mut html = String::new();
        let mut chars = 0;
        for (i, tr) in xml::children(tbl, "tr").enumerate() {
            let cells: Vec<String> = xml::children(tr, "tc")
                .map(|tc| {
                    let paras: Vec<String> = xml::descendants(tc, "p").map(|p| xml::descendants(p, "t").map(xml::text_of).collect::<String>()).collect();
                    paras.join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
                })
                .collect();
            chars += cells.iter().map(|c| c.chars().count()).sum::<usize>();
            let line = text::escape(&cells.join(" | "));
            if html.chars().count() + line.chars().count() > MAX_TEXT_CHARS {
                break;
            }
            html.push_str(&if header && i == 0 { format!("<p><strong>{line}</strong></p>") } else { format!("<p>{line}</p>") });
        }
        (html, chars)
    }
}

// -- free helpers -----------------------------------------------------------------

/// A line from `a` to `b` as SVG, with its dashes and arrowheads.
#[allow(clippy::too_many_arguments)]
fn line_svg(a: (f64, f64), b: (f64, f64), size: &Size, width: f64, color: &str, dash: Option<BorderStyle>, arrows: (bool, bool), head: f64) -> String {
    let (w, h) = (size.width, size.height);
    let length = (b.0 - a.0).hypot(b.1 - a.1).max(1.0);
    let (ux, uy) = ((b.0 - a.0) / length, (b.1 - a.1) / length);
    let pattern = match dash {
        Some(BorderStyle::Dotted) => format!(" stroke-dasharray=\"{width:.1} {width:.1}\""),
        Some(_) => format!(" stroke-dasharray=\"{:.1} {:.1}\"", width * 4.0, width * 3.0),
        None => String::new(),
    };
    // The stroke stops inside an arrowhead, so it doesn't blunt the point.
    let inset = |on: bool| if on { (head * 0.7).min(length / 2.0) } else { 0.0 };
    let (s, e) = (inset(arrows.0), inset(arrows.1));
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.1} {h:.1}\"><line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{color}\" stroke-width=\"{width:.1}\"{pattern}/>",
        a.0 + ux * s,
        a.1 + uy * s,
        b.0 - ux * e,
        b.1 - uy * e
    );
    // `(dx, dy)` points out of the line at that end.
    for (on, (x, y), dx, dy) in [(arrows.0, a, -ux, -uy), (arrows.1, b, ux, uy)] {
        if on {
            let (bx, by, half) = (x - dx * head, y - dy * head, head / 2.0);
            out.push_str(&format!("<polygon points=\"{x:.1},{y:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"{color}\"/>", bx - dy * half, by + dx * half, bx + dy * half, by - dx * half));
        }
    }
    out.push_str("</svg>");
    out
}

fn sp_pr<'a, 'b>(n: Node<'a, 'b>) -> Option<Node<'a, 'b>> {
    xml::child(n, "spPr")
}

fn lst_style<'a, 'b>(n: Node<'a, 'b>) -> Option<Node<'a, 'b>> {
    xml::child(n, "txBody").and_then(|t| xml::child(t, "lstStyle"))
}

fn loc<const N: usize>(locale: &str, text: impl Into<String>) -> Localized<N> {
    let key = LocaleKey::try_from(locale).unwrap_or_else(|_| LocaleKey::try_from("en").expect("valid locale"));
    Localized(std::collections::BTreeMap::from([(key, text.into())]))
}

fn approximation(plan: &Plan) -> &'static str {
    match plan.kind {
        ShapeKind::Rectangle => "a rectangle",
        ShapeKind::Triangle => "a triangle",
        ShapeKind::RightTriangle => "a right triangle",
        ShapeKind::Arrow => "an arrow",
        ShapeKind::Star => "a five-point star",
        ShapeKind::Circle => "an ellipse",
        ShapeKind::Line => "a line",
    }
}

fn rotation(xf: &Xfrm, plan: Plan) -> f64 {
    geom::normalize_degrees(xf.rot + plan.turn)
}

/// A block box from a frame; a 90 or 270 degree `turn` swaps width and
/// height about the centre, so the turned shape fills the original frame.
fn boxed(x: f64, y: f64, w: f64, h: f64, turn: f64) -> (Position, Size) {
    let (w, h) = (w.max(1.0), h.max(1.0));
    if turn == 90.0 || turn == 270.0 {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        return (Position { x: cx - h / 2.0, y: cy - w / 2.0 }, Size { width: h, height: w });
    }
    (Position { x, y }, Size { width: w, height: h })
}

/// The text area of a shape: its frame less the insets, moved with the
/// rotation about the frame's centre.
fn text_box(xf: &Xfrm, space: &Space, body: &BodyProps) -> (Position, Size) {
    let (x, y) = space.point(xf.x, xf.y);
    let (w, h) = space.len(xf.cx, xf.cy);
    let (l, t) = space.len(body.insets[0], body.insets[1]);
    let (r, b) = space.len(body.insets[2], body.insets[3]);
    let (iw, ih) = ((w - l - r).max(1.0), (h - t - b).max(1.0));
    let (dx, dy) = ((l - r) / 2.0, (t - b) / 2.0);
    let (sin, cos) = xf.rot.to_radians().sin_cos();
    let (cx, cy) = (x + w / 2.0 + dx * cos - dy * sin, y + h / 2.0 + dx * sin + dy * cos);
    (Position { x: cx - iw / 2.0, y: cy - ih / 2.0 }, Size { width: iw, height: ih })
}

fn extension(path: &str) -> String {
    path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// A picture's crop as fractions: left, top, right, bottom.
fn crop(n: Node) -> (f64, f64, f64, f64) {
    let f = |name: &str| (xml::num(n, name).unwrap_or(0.0) / 100_000.0).max(0.0);
    (f("l"), f("t"), f("r"), f("b"))
}

/// The part of a picture a crop keeps, as the fractions an image block's
/// own crop takes; `None` when it keeps nothing.
fn inner_crop((l, t, r, b): (f64, f64, f64, f64)) -> Option<ImageCrop> {
    let (w, h) = (1.0 - l - r, 1.0 - t - b);
    (l < 1.0 && t < 1.0 && w >= 0.001 && h >= 0.001).then(|| ImageCrop { x: l, y: t, width: w.min(1.0 - l), height: h.min(1.0 - t) })
}

/// Show only part of a picture: the full image is laid out so the kept
/// part falls on the frame, and a clip path cuts it to the frame.
fn cropped(frame_pos: Position, frame: Size, (l, t, r, b): (f64, f64, f64, f64)) -> Option<(Position, Size, ClipPath)> {
    let (kw, kh) = (1.0 - l - r, 1.0 - t - b);
    if kw < 1.0 / MAX_CROP_ZOOM || kh < 1.0 / MAX_CROP_ZOOM {
        return None;
    }
    let (w, h) = (frame.width / kw, frame.height / kh);
    let (ox, oy) = (l * w, t * h);
    let d = format!("M{ox:.2} {oy:.2} h{:.2} v{:.2} h-{:.2} Z", frame.width, frame.height, frame.width);
    Some((Position { x: frame_pos.x - ox, y: frame_pos.y - oy }, Size { width: w, height: h }, ClipPath::Path { d }))
}

/// A mask for a picture drawn in an ellipse or rounded rectangle.
fn geometry_clip(sppr: Option<Node>, w: f64, h: f64) -> Option<ClipPath> {
    let g = sppr.and_then(|s| xml::child(s, "prstGeom"))?;
    match xml::attr(g, "prst")? {
        "ellipse" => Some(ClipPath::Preset { shape: ClipPreset::Ellipse, params: None }),
        "roundRect" => {
            let adj = xml::child(g, "avLst").and_then(|l| xml::child(l, "gd")).and_then(|gd| xml::attr(gd, "fmla")?.strip_prefix("val ")?.trim().parse::<f64>().ok());
            let r = (adj.unwrap_or(16_667.0) / 100_000.0).clamp(0.0, 0.5) * w.min(h);
            Some(ClipPath::Preset { shape: ClipPreset::RoundedRect, params: Some(ClipPresetParams { tl: Some(r), tr: Some(r), br: Some(r), bl: Some(r), ..Default::default() }) })
        }
        _ => None,
    }
}

/// Where a media shape's file is.
enum MediaRef {
    Internal(String),
    Url(String),
}

struct MediaTarget {
    audio: bool,
    target: MediaRef,
}

/// The audio or video file named by a picture's `nvPr`, if any. The
/// embedded copy (`p14:media`) wins over the link.
fn media_target(nvpr: Node, rels: &Rels) -> Option<MediaTarget> {
    let file = nvpr.children().find(|c| xml::is(*c, "videoFile") || xml::is(*c, "audioFile") || xml::is(*c, "wavAudioFile") || xml::is(*c, "quickTimeFile"));
    let audio = file.is_some_and(|f| !xml::is(f, "videoFile") && !xml::is(f, "quickTimeFile"));
    let embedded = xml::find(nvpr, "media").and_then(|m| xml::rattr(m, "embed")).and_then(|id| rels.path(id));
    if let Some(p) = embedded {
        return Some(MediaTarget { audio, target: MediaRef::Internal(p) });
    }
    let file = file?;
    let id = xml::rattr(file, "link").or_else(|| xml::rattr(file, "embed"))?;
    let rel = rels.get(id)?;
    let target = if rel.external { MediaRef::Url(rel.target.trim().to_owned()) } else { MediaRef::Internal(rels.path(id)?) };
    Some(MediaTarget { audio, target })
}
