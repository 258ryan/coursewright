//! Text bodies: the style a run ends up with after inheritance, and the
//! sanitised HTML SCORMCraft text blocks take.
//!
//! A run's look comes from, lowest first: the presentation's default text
//! style, the master's title/body/other style, the shape's own style
//! reference, the master placeholder's list style, the layout placeholder's,
//! the shape's, then the paragraph and the run itself. Callers build that
//! list of [`LstStyle`]s; [`convert`] folds it per paragraph level.
//!
//! The HTML uses only what SCORMCraft's sanitiser keeps: `p`, `ul`/`ol`/`li`,
//! `br`, `strong`, `em`, `u`, `s`, `sub`, `sup`, `span` with a handful of
//! typography declarations, and `a` with an https or mailto link. What
//! every run shares with the first one is set once on the block's
//! `TextStyle`, so a plain text box stays plain markup.

use scormcraft_core::schema::{FontWeight, TextStyle, TextTransform, VerticalAlign};
use scormcraft_core::Color;
use roxmltree::Node;

use crate::color::{Palette, Rgba};
use crate::notes::Notes;
use crate::rels::{link_of, Link, Rels};
use crate::xml;

/// Font size when nothing in the chain sets one, in points.
const DEFAULT_PT: f64 = 18.0;
/// PowerPoint's "single" line spacing, as a multiple of the font size.
const SINGLE_SPACING: f64 = 1.2;
/// Deepest list nesting kept.
const MAX_LIST_DEPTH: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Algn {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bullet {
    None,
    Char,
    Numbered,
}

/// Run properties; `None` means "not set here, inherit".
#[derive(Debug, Clone, Default)]
pub struct RProps {
    /// Points.
    pub size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub color: Option<Rgba>,
    /// Marker-pen colour behind the text.
    pub highlight: Option<Rgba>,
    pub font: Option<String>,
    /// Extra character spacing, points.
    pub spacing: Option<f64>,
    pub caps: Option<bool>,
    /// Percent of the font size; positive is superscript.
    pub baseline: Option<f64>,
}

impl RProps {
    fn over(&mut self, o: &RProps) {
        macro_rules! take {
            ($($f:ident),*) => { $(if o.$f.is_some() { self.$f = o.$f.clone(); })* };
        }
        take!(size, bold, italic, underline, strike, color, highlight, font, spacing, caps, baseline);
    }

    fn read(n: Node, pal: &Palette) -> RProps {
        let mut p = RProps {
            size: xml::num(n, "sz").map(|v| v / 100.0).filter(|v| *v > 0.0),
            bold: xml::flag(n, "b"),
            italic: xml::flag(n, "i"),
            underline: xml::attr(n, "u").map(|u| u != "none"),
            strike: xml::attr(n, "strike").map(|s| s != "noStrike"),
            spacing: xml::num(n, "spc").map(|v| v / 100.0),
            caps: xml::attr(n, "cap").map(|c| c == "all"),
            baseline: xml::num(n, "baseline").map(|v| v / 1000.0),
            ..RProps::default()
        };
        if let Some(fill) = xml::child(n, "solidFill") {
            p.color = pal.color_in(fill, None);
        }
        if let Some(h) = xml::child(n, "highlight") {
            p.highlight = pal.color_in(h, None);
        }
        if let Some(latin) = xml::child(n, "latin") {
            p.font = xml::attr(latin, "typeface").and_then(|t| pal.font(t));
        }
        p
    }
}

/// `a:spcBef` or `a:spcAft`.
#[derive(Debug, Clone, Copy)]
pub enum Gap {
    Points(f64),
    /// A multiple of the line.
    Lines(f64),
}

impl Gap {
    fn read(n: Node) -> Option<Gap> {
        if let Some(v) = xml::child(n, "spcPts").and_then(|s| xml::num(s, "val")) {
            return Some(Gap::Points(v / 100.0));
        }
        xml::child(n, "spcPct").and_then(|s| xml::num(s, "val")).map(|v| Gap::Lines(v / 100_000.0))
    }

    fn px(gap: Option<Gap>, font_px: f64, px_per_pt: f64) -> f64 {
        let px = match gap {
            Some(Gap::Points(pt)) => pt * px_per_pt,
            Some(Gap::Lines(n)) => n * font_px * SINGLE_SPACING,
            None => 0.0,
        };
        px.clamp(0.0, 500.0)
    }
}

/// Paragraph properties plus the run defaults that go with them.
#[derive(Debug, Clone, Default)]
pub struct PProps {
    pub align: Option<Algn>,
    pub bullet: Option<Bullet>,
    /// Line spacing as a multiple of "single".
    pub line_pct: Option<f64>,
    /// Exact line spacing, points.
    pub line_pts: Option<f64>,
    /// Space around the paragraph.
    pub space_before: Option<Gap>,
    pub space_after: Option<Gap>,
    pub run: RProps,
}

impl PProps {
    fn over(&mut self, o: &PProps) {
        if o.align.is_some() {
            self.align = o.align;
        }
        if o.bullet.is_some() {
            self.bullet = o.bullet;
        }
        if o.line_pct.is_some() || o.line_pts.is_some() {
            self.line_pct = o.line_pct;
            self.line_pts = o.line_pts;
        }
        if o.space_before.is_some() {
            self.space_before = o.space_before;
        }
        if o.space_after.is_some() {
            self.space_after = o.space_after;
        }
        self.run.over(&o.run);
    }

    /// Read an `a:pPr` or `a:lvlNpPr` element.
    fn read(n: Node, pal: &Palette) -> PProps {
        let mut p = PProps {
            align: xml::attr(n, "algn").and_then(|a| match a {
                "l" => Some(Algn::Left),
                "ctr" => Some(Algn::Center),
                "r" => Some(Algn::Right),
                "just" | "dist" | "justLow" => Some(Algn::Justify),
                _ => None,
            }),
            ..PProps::default()
        };
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "buNone" => p.bullet = Some(Bullet::None),
                "buChar" | "buBlip" => p.bullet = Some(Bullet::Char),
                "buAutoNum" => p.bullet = Some(Bullet::Numbered),
                "lnSpc" => {
                    if let Some(pct) = xml::child(c, "spcPct").and_then(|s| xml::num(s, "val")) {
                        p.line_pct = Some(pct / 100_000.0);
                    } else if let Some(pts) = xml::child(c, "spcPts").and_then(|s| xml::num(s, "val")) {
                        p.line_pts = Some(pts / 100.0);
                    }
                }
                "spcBef" => p.space_before = Gap::read(c),
                "spcAft" => p.space_after = Gap::read(c),
                "defRPr" => p.run = RProps::read(c, pal),
                _ => {}
            }
        }
        p
    }
}

/// The nine level styles of a `lstStyle`, `defaultTextStyle` or one of the
/// master's `titleStyle`/`bodyStyle`/`otherStyle`.
#[derive(Debug, Clone, Default)]
pub struct LstStyle {
    lvl: [PProps; 9],
}

impl LstStyle {
    pub fn read(n: Option<Node>, pal: &Palette) -> LstStyle {
        let mut s = LstStyle::default();
        let Some(n) = n else { return s };
        for (i, slot) in s.lvl.iter_mut().enumerate() {
            if let Some(l) = xml::child(n, &format!("lvl{}pPr", i + 1)) {
                *slot = PProps::read(l, pal);
            }
        }
        s
    }

    /// A style that only sets run defaults, at every level (a shape's
    /// `p:style` font reference).
    pub fn of_run(run: RProps) -> LstStyle {
        let mut s = LstStyle::default();
        for l in &mut s.lvl {
            l.run = run.clone();
        }
        s
    }
}

/// Body-level properties of a text box, merged from placeholder to shape.
#[derive(Debug, Clone)]
pub struct BodyProps {
    pub anchor: VerticalAlign,
    /// Insets in EMU: left, top, right, bottom.
    pub insets: [f64; 4],
    /// `normAutofit fontScale`, 1.0 when none.
    pub font_scale: f64,
    pub vertical_text: bool,
    /// `wrap="none"`: the text runs on in one line.
    pub no_wrap: bool,
}

impl BodyProps {
    /// `nodes` are `a:bodyPr` elements, lowest priority first.
    pub fn merge(nodes: &[Node]) -> BodyProps {
        let mut b = BodyProps { anchor: VerticalAlign::Top, insets: [91_440.0, 45_720.0, 91_440.0, 45_720.0], font_scale: 1.0, vertical_text: false, no_wrap: false };
        for n in nodes {
            match xml::attr(*n, "anchor") {
                Some("ctr") => b.anchor = VerticalAlign::Center,
                Some("b") => b.anchor = VerticalAlign::Bottom,
                Some("t") => b.anchor = VerticalAlign::Top,
                _ => {}
            }
            for (i, name) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
                if let Some(v) = xml::num(*n, name) {
                    b.insets[i] = v.max(0.0);
                }
            }
            if let Some(w) = xml::attr(*n, "wrap") {
                b.no_wrap = w == "none";
            }
            if let Some(v) = xml::attr(*n, "vert") {
                b.vertical_text = v != "horz";
            }
            if let Some(fit) = xml::child(*n, "normAutofit") {
                b.font_scale = xml::num(fit, "fontScale").map_or(1.0, |v| (v / 100_000.0).clamp(0.1, 1.0));
            } else if xml::child(*n, "noAutofit").is_some() || xml::child(*n, "spAutoFit").is_some() {
                b.font_scale = 1.0;
            }
        }
        b
    }
}

/// What text conversion needs from its surroundings.
pub struct TextEnv<'a> {
    pub pal: &'a Palette,
    pub rels: &'a Rels,
    /// Stage pixels per point of font size.
    pub px_per_pt: f64,
}

/// A converted text body.
#[derive(Debug)]
pub struct TextBody {
    /// One entry per paragraph, or per whole list, already sanitiser-safe.
    pub units: Vec<String>,
    /// The text alone, paragraphs joined with newlines.
    pub plain: String,
    pub style: TextStyle,
    /// The largest font size in the body, stage pixels.
    pub max_px: f64,
    /// The first click target found on a run that HTML cannot carry (a jump
    /// to a slide); the caller turns it into a trigger on the block.
    pub jump: Option<Link>,
}

struct Span {
    text: String,
    props: RProps,
    href: Option<String>,
    is_break: bool,
}

struct Para {
    level: usize,
    props: PProps,
    spans: Vec<Span>,
}

/// Convert a `p:txBody`. `stack` holds the list styles, lowest priority
/// first; `body` carries the merged `bodyPr`.
pub fn convert(txbody: Node, stack: &[LstStyle], body: &BodyProps, env: &TextEnv, notes: &mut Notes) -> TextBody {
    let mut jump = None;
    let mut paras: Vec<Para> = Vec::new();
    for p in xml::children(txbody, "p") {
        let ppr = xml::child(p, "pPr");
        let level = ppr.and_then(|n| xml::num(n, "lvl")).map_or(0, |v| (v as usize).min(8));
        let mut props = PProps::default();
        for s in stack {
            props.over(&s.lvl[level]);
        }
        if let Some(n) = ppr {
            props.over(&PProps::read(n, env.pal));
        }
        let mut spans = Vec::new();
        for c in p.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "r" | "fld" => {
                    let text = xml::child(c, "t").map(xml::text_of).unwrap_or_default();
                    let mut run = props.run.clone();
                    let mut href = None;
                    if let Some(rpr) = xml::child(c, "rPr") {
                        run.over(&RProps::read(rpr, env.pal));
                        if let Some(h) = xml::child(rpr, "hlinkClick") {
                            match link_of(h, env.rels) {
                                Some(Link::Url(u)) if is_safe_href(&u) => href = Some(u),
                                Some(Link::Url(u)) => notes.add(format!("A link to {} was dropped: only https and mailto links are kept.", clip(&u, 60))),
                                Some(other) => {
                                    jump.get_or_insert(other);
                                }
                                None => {}
                            }
                        }
                    }
                    spans.push(Span { text, props: run, href, is_break: false });
                }
                "br" => spans.push(Span { text: String::new(), props: props.run.clone(), href: None, is_break: true }),
                _ => {}
            }
        }
        paras.push(Para { level, props, spans });
    }
    // Trailing empty paragraphs only add blank space at the bottom.
    while paras.last().is_some_and(|p| p.spans.iter().all(|s| !s.is_break && s.text.trim().is_empty())) && paras.len() > 1 {
        paras.pop();
    }

    let first = paras.iter().find_map(|p| p.spans.iter().find(|s| !s.text.trim().is_empty()).map(|s| (p, s)));
    let (base_para, base_run) = match first {
        Some((p, s)) => (p.props.clone(), s.props.clone()),
        None => {
            let mut p = PProps::default();
            for s in stack {
                p.over(&s.lvl[0]);
            }
            let r = p.run.clone();
            (p, r)
        }
    };

    let k = env.px_per_pt * body.font_scale;
    let base_px = base_run.size.unwrap_or(DEFAULT_PT) * k;
    let mut style = TextStyle {
        font_family: base_run.font.clone().map(|f| clean_family(&f)).unwrap_or_else(|| TextStyle::default().font_family),
        font_size: base_px.clamp(1.0, 1000.0),
        font_weight: if base_run.bold == Some(true) { FontWeight::W700 } else { FontWeight::W400 },
        font_style: if base_run.italic == Some(true) { scormcraft_core::schema::FontStyle::Italic } else { Default::default() },
        color: Color::try_from(base_run.color.unwrap_or(Rgba::BLACK).css()).unwrap_or_else(|_| Color::hex("#000000")),
        text_align: match base_para.align.unwrap_or(Algn::Left) {
            Algn::Left => scormcraft_core::schema::TextAlign::Left,
            Algn::Center => scormcraft_core::schema::TextAlign::Center,
            Algn::Right => scormcraft_core::schema::TextAlign::Right,
            Algn::Justify => scormcraft_core::schema::TextAlign::Justify,
        },
        vertical_align: body.anchor,
        line_height: line_height(&base_para, base_px, env.px_per_pt),
        letter_spacing: (base_run.spacing.unwrap_or(0.0) * k).clamp(-20.0, 100.0),
        text_transform: if base_run.caps == Some(true) { TextTransform::Uppercase } else { TextTransform::None },
        ..TextStyle::default()
    };
    style.font_size = (style.font_size * 100.0).round() / 100.0;
    // PowerPoint never cuts text off: words that don't fit run on past the
    // box (a long title's last word below it), so they show here too.
    style.overflow = Some(if body.no_wrap { scormcraft_core::schema::TextOverflow::Expand } else { scormcraft_core::schema::TextOverflow::ExpandY });

    let mixed_fonts = paras.iter().flat_map(|p| &p.spans).any(|s| !s.text.trim().is_empty() && s.props.font != base_run.font && s.props.font.is_some());
    if mixed_fonts {
        notes.add("A text box mixes fonts; it uses the first font throughout.");
    }

    let mut max_px: f64 = 0.0;
    let mut units: Vec<String> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut open_lists: Vec<&'static str> = Vec::new();
    let mut list_html = String::new();
    let base_align = base_para.align.unwrap_or(Algn::Left);

    // Browsers put a gap between paragraphs and lists; PowerPoint only the
    // gap the deck asks for. A lone paragraph has none to override.
    let several = paras.len() > 1;
    for para in &paras {
        let inner: String = para.spans.iter().map(|s| span_html(s, &base_run, k, base_px)).collect();
        let text: String = para.spans.iter().map(|s| if s.is_break { "\n" } else { s.text.as_str() }).collect();
        for s in para.spans.iter().filter(|s| !s.text.trim().is_empty()) {
            max_px = max_px.max(s.props.size.unwrap_or(DEFAULT_PT) * k);
        }
        let bullet = para.props.bullet.unwrap_or(Bullet::None);
        if bullet != Bullet::None && !text.trim().is_empty() {
            let (tag, depth) = (if bullet == Bullet::Numbered { "ol" } else { "ul" }, (para.level + 1).min(MAX_LIST_DEPTH));
            while open_lists.len() > depth {
                list_html.push_str(&format!("</li></{}>", open_lists.pop().unwrap_or("ul")));
            }
            if open_lists.len() == depth {
                list_html.push_str("</li>");
            }
            while open_lists.len() < depth {
                list_html.push_str(&format!("<{tag}>"));
                open_lists.push(tag);
            }
            list_html.push_str(&format!("<li>{inner}"));
            plain.push(text);
            continue;
        }
        if !open_lists.is_empty() {
            while let Some(t) = open_lists.pop() {
                list_html.push_str(&format!("</li></{t}>"));
            }
            units.push(flush_list(std::mem::take(&mut list_html), several));
        }
        let align = para.props.align.unwrap_or(Algn::Left);
        let mut css = Vec::new();
        if align != base_align {
            css.push(format!("text-align:{}", align_css(align)));
        }
        if several {
            let size = para.spans.iter().find_map(|s| s.props.size).unwrap_or(DEFAULT_PT) * k;
            css.push(format!("margin-top:{:.0}px", Gap::px(para.props.space_before, size, env.px_per_pt)));
            css.push(format!("margin-bottom:{:.0}px", Gap::px(para.props.space_after, size, env.px_per_pt)));
        }
        let attr = if css.is_empty() { String::new() } else { format!(" style=\"{}\"", css.join(";")) };
        let inner = if inner.is_empty() { "<br>".to_owned() } else { inner };
        units.push(format!("<p{attr}>{inner}</p>"));
        plain.push(text);
    }
    if !open_lists.is_empty() {
        while let Some(t) = open_lists.pop() {
            list_html.push_str(&format!("</li></{t}>"));
        }
        units.push(flush_list(list_html, several));
    }
    TextBody { units, plain: plain.join("\n"), style, max_px, jump }
}

/// A finished list, without the browser's gap around it among other text.
fn flush_list(html: String, several: bool) -> String {
    if !several {
        return html;
    }
    let tag_end = html.find('>').unwrap_or(0);
    format!("{} style=\"margin-top:0px;margin-bottom:0px\"{}", &html[..tag_end], &html[tag_end..])
}

fn align_css(a: Algn) -> &'static str {
    match a {
        Algn::Left => "left",
        Algn::Center => "center",
        Algn::Right => "right",
        Algn::Justify => "justify",
    }
}

fn line_height(p: &PProps, font_px: f64, px_per_pt: f64) -> f64 {
    let ratio = match (p.line_pts, p.line_pct) {
        (Some(pts), _) => pts * px_per_pt / font_px.max(1.0),
        (None, Some(pct)) => pct * SINGLE_SPACING,
        (None, None) => SINGLE_SPACING,
    };
    (ratio.clamp(0.5, 3.0) * 100.0).round() / 100.0
}

/// Only the characters a CSS font name can safely carry.
fn clean_family(name: &str) -> String {
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        TextStyle::default().font_family
    } else {
        clean.chars().take(100).collect()
    }
}

pub fn is_safe_href(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    (l.starts_with("https://") && l.len() > 8 && !l.contains(char::is_whitespace)) || l.starts_with("mailto:")
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("    "),
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// One run as HTML: only what differs from the block's own style.
fn span_html(s: &Span, base: &RProps, k: f64, base_px: f64) -> String {
    if s.is_break {
        return "<br>".into();
    }
    if s.text.is_empty() {
        return String::new();
    }
    let mut css: Vec<String> = Vec::new();
    let px = s.props.size.unwrap_or(DEFAULT_PT) * k;
    if (px - base_px).abs() > 0.5 && (1.0..10_000.0).contains(&px) {
        css.push(format!("font-size:{px:.1}px"));
    }
    if s.props.color != base.color {
        if let Some(c) = s.props.color {
            css.push(format!("color:{}", c.css()));
        }
    }
    // A block has no highlight of its own, so each highlighted run carries it.
    if let Some(c) = s.props.highlight {
        css.push(format!("background-color:{}", c.css()));
    }
    // The block takes its first run's font; a run in another one says so.
    if s.props.font != base.font {
        if let Some(f) = &s.props.font {
            css.push(format!("font-family:{}", clean_family(f)));
        }
    }
    let spacing = s.props.spacing.unwrap_or(0.0) * k;
    if (spacing - base.spacing.unwrap_or(0.0) * k).abs() > 0.05 && (0.0..1000.0).contains(&spacing) {
        css.push(format!("letter-spacing:{spacing:.2}px"));
    }
    if s.props.caps.unwrap_or(false) != base.caps.unwrap_or(false) {
        css.push(format!("text-transform:{}", if s.props.caps == Some(true) { "uppercase" } else { "none" }));
    }
    let (bold, base_bold) = (s.props.bold == Some(true), base.bold == Some(true));
    if bold != base_bold && base_bold {
        css.push("font-weight:normal".into());
    }
    let (italic, base_italic) = (s.props.italic == Some(true), base.italic == Some(true));
    if italic != base_italic && base_italic {
        css.push("font-style:normal".into());
    }

    let mut html = escape(&s.text);
    let wrap = |html: String, tag: &str| format!("<{tag}>{html}</{tag}>");
    if s.props.strike == Some(true) {
        html = wrap(html, "s");
    }
    if s.props.underline == Some(true) && s.href.is_none() {
        html = wrap(html, "u");
    }
    if italic && !base_italic {
        html = wrap(html, "em");
    }
    if bold && !base_bold {
        html = wrap(html, "strong");
    }
    match s.props.baseline {
        Some(b) if b > 0.0 => html = wrap(html, "sup"),
        Some(b) if b < 0.0 => html = wrap(html, "sub"),
        _ => {}
    }
    if !css.is_empty() {
        html = format!("<span style=\"{}\">{html}</span>", css.join(";"));
    }
    if let Some(href) = &s.href {
        html = format!("<a href=\"{}\">{html}</a>", escape(href));
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Theme;

    const NS: &str = "xmlns:a='http://schemas.openxmlformats.org/drawingml/2006/main' xmlns:p='http://schemas.openxmlformats.org/presentationml/2006/main' xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'";

    fn run(body_xml: &str, lst: &str) -> (TextBody, Notes) {
        let src = format!("<p:txBody {NS}><a:bodyPr/>{body_xml}</p:txBody>");
        let doc = xml::parse(&src).unwrap();
        let pal = Palette::new(Theme::office(), None);
        let rels = Rels::default();
        let env = TextEnv { pal: &pal, rels: &rels, px_per_pt: 4.0 / 3.0 };
        let lst_doc_src = format!("<a:lstStyle {NS}>{lst}</a:lstStyle>");
        let lst_doc = xml::parse(&lst_doc_src).unwrap();
        let stack = [LstStyle::read(Some(lst_doc.root_element()), &pal)];
        let mut notes = Notes::default();
        let out = convert(doc.root_element(), &stack, &BodyProps::merge(&[]), &env, &mut notes);
        (out, notes)
    }

    #[test]
    fn plain_text_keeps_its_style_on_the_block() {
        let (t, _) = run(
            "<a:p><a:pPr algn='ctr'/><a:r><a:rPr sz='4400' b='1' i='1' spc='300'><a:solidFill><a:srgbClr val='B30000'/></a:solidFill><a:latin typeface='Impact'/></a:rPr><a:t>SAFETY &amp; CARE</a:t></a:r></a:p>",
            "",
        );
        assert_eq!(t.units, ["<p>SAFETY &amp; CARE</p>"]);
        assert_eq!(t.plain, "SAFETY & CARE");
        assert_eq!(t.style.font_family, "Impact");
        assert_eq!(t.style.font_size, 58.67);
        assert_eq!(t.style.font_weight, FontWeight::W700);
        assert_eq!(t.style.font_style, scormcraft_core::schema::FontStyle::Italic);
        assert_eq!(t.style.color.as_str(), "#b30000");
        assert_eq!(t.style.text_align, scormcraft_core::schema::TextAlign::Center);
        assert_eq!(t.style.letter_spacing, 4.0);
    }

    #[test]
    fn runs_differing_from_the_first_get_inline_formatting() {
        let (t, _) = run(
            "<a:p><a:r><a:rPr sz='2000'/><a:t>plain </a:t></a:r><a:r><a:rPr sz='2000' b='1' u='sng'/><a:t>bold</a:t></a:r>\
             <a:r><a:rPr sz='2000' i='1'><a:solidFill><a:srgbClr val='FF0000'/></a:solidFill></a:rPr><a:t> red</a:t></a:r>\
             <a:r><a:rPr sz='3000' strike='sngStrike' baseline='30000'/><a:t>x2</a:t></a:r></a:p>",
            "",
        );
        let h = &t.units[0];
        assert!(h.contains("<strong><u>bold</u></strong>"), "{h}");
        assert!(h.contains("<em>"), "{h}");
        assert!(h.contains("color:#ff0000"), "{h}");
        assert!(h.contains("<sup>") && h.contains("<s>") && h.contains("font-size:40.0px"), "{h}");
    }

    #[test]
    fn size_and_bullets_inherit_from_the_list_style() {
        let lst = "<a:lvl1pPr><a:buChar char='•'/><a:defRPr sz='3200'/></a:lvl1pPr><a:lvl2pPr><a:buChar char='-'/><a:defRPr sz='2800'/></a:lvl2pPr>";
        let (t, _) = run(
            "<a:p><a:r><a:t>one</a:t></a:r></a:p><a:p><a:pPr lvl='1'/><a:r><a:t>nested</a:t></a:r></a:p><a:p><a:r><a:t>two</a:t></a:r></a:p>\
             <a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>after</a:t></a:r></a:p>",
            lst,
        );
        assert_eq!(t.style.font_size, 42.67, "32pt");
        assert_eq!(t.units.len(), 2);
        assert_eq!(t.units[0], "<ul style=\"margin-top:0px;margin-bottom:0px\"><li>one<ul><li><span style=\"font-size:37.3px\">nested</span></li></ul></li><li>two</li></ul>");
        assert_eq!(t.units[1], "<p style=\"margin-top:0px;margin-bottom:0px\">after</p>");
        assert_eq!(t.plain, "one\nnested\ntwo\nafter");
    }

    #[test]
    fn numbered_lists_and_alignment_differences() {
        let (t, _) = run(
            "<a:p><a:pPr algn='l'><a:buAutoNum type='arabicPeriod'/></a:pPr><a:r><a:t>a</a:t></a:r></a:p>\
             <a:p><a:pPr algn='r'/><a:r><a:t>right</a:t></a:r></a:p>",
            "",
        );
        assert_eq!(t.units[0], "<ol style=\"margin-top:0px;margin-bottom:0px\"><li>a</li></ol>");
        assert_eq!(t.units[1], "<p style=\"text-align:right;margin-top:0px;margin-bottom:0px\">right</p>");
    }

    #[test]
    fn line_breaks_blank_paragraphs_and_escaping() {
        let (t, _) = run(
            "<a:p><a:r><a:t>a&lt;b</a:t></a:r><a:br/><a:r><a:t>\"q\"</a:t></a:r></a:p><a:p/><a:p><a:r><a:t>z</a:t></a:r></a:p><a:p/>",
            "",
        );
        assert_eq!(t.units, ["<p style=\"margin-top:0px;margin-bottom:0px\">a&lt;b<br>&quot;q&quot;</p>", "<p style=\"margin-top:0px;margin-bottom:0px\"><br></p>", "<p style=\"margin-top:0px;margin-bottom:0px\">z</p>"]);
    }

    #[test]
    fn line_spacing_and_caps() {
        let (t, _) = run("<a:p><a:pPr><a:lnSpc><a:spcPct val='150000'/></a:lnSpc></a:pPr><a:r><a:rPr cap='all'/><a:t>x</a:t></a:r></a:p>", "");
        assert_eq!(t.style.line_height, 1.8);
        assert_eq!(t.style.text_transform, TextTransform::Uppercase);
        let (t, _) = run("<a:p><a:pPr><a:lnSpc><a:spcPts val='3600'/></a:lnSpc></a:pPr><a:r><a:rPr sz='2400'/><a:t>x</a:t></a:r></a:p>", "");
        assert_eq!(t.style.line_height, 1.5);
    }

    #[test]
    fn links_keep_https_and_turn_other_targets_into_a_jump() {
        let rels_xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="rId1" Type="http://x/relationships/hyperlink" Target="https://example.com/a?b=1&amp;c=2" TargetMode="External"/>
          <Relationship Id="rId2" Type="http://x/relationships/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>
          <Relationship Id="rId3" Type="http://x/relationships/slide" Target="slide3.xml"/></Relationships>"#;
        let pkg = crate::archive::Package::read(&crate::archive::testing::zip_of(&[("ppt/slides/_rels/s.xml.rels", rels_xml.as_bytes())])).unwrap();
        let rels = Rels::load(&pkg, "ppt/slides/s.xml");
        let pal = Palette::new(Theme::office(), None);
        let env = TextEnv { pal: &pal, rels: &rels, px_per_pt: 1.0 };
        let src = format!(
            "<p:txBody {NS}><a:p><a:r><a:rPr><a:hlinkClick r:id='rId1'/></a:rPr><a:t>site</a:t></a:r>\
             <a:r><a:rPr><a:hlinkClick r:id='rId2'/></a:rPr><a:t> bad</a:t></a:r>\
             <a:r><a:rPr><a:hlinkClick r:id='rId3' action='ppaction://hlinksldjump'/></a:rPr><a:t> jump</a:t></a:r></a:p></p:txBody>"
        );
        let doc = xml::parse(&src).unwrap();
        let mut notes = Notes::default();
        let t = convert(doc.root_element(), &[], &BodyProps::merge(&[]), &env, &mut notes);
        assert_eq!(t.units[0], "<p><a href=\"https://example.com/a?b=1&amp;c=2\">site</a> bad jump</p>");
        assert_eq!(t.jump, Some(Link::Slide("ppt/slides/slide3.xml".into())));
        assert_eq!(notes.into_vec().len(), 1);
    }

    #[test]
    fn autofit_scales_fonts_and_mixed_fonts_are_noted() {
        let src = format!(
            "<p:txBody {NS}><a:bodyPr><a:normAutofit fontScale='50000'/></a:bodyPr><a:p><a:r><a:rPr sz='2000'><a:latin typeface='Arial'/></a:rPr><a:t>a</a:t></a:r><a:r><a:rPr sz='2000'><a:latin typeface='Courier'/></a:rPr><a:t>b</a:t></a:r></a:p></p:txBody>"
        );
        let doc = xml::parse(&src).unwrap();
        let pal = Palette::new(Theme::office(), None);
        let rels = Rels::default();
        let env = TextEnv { pal: &pal, rels: &rels, px_per_pt: 1.0 };
        let bp = BodyProps::merge(&[xml::child(doc.root_element(), "bodyPr").unwrap()]);
        let mut notes = Notes::default();
        let t = convert(doc.root_element(), &[], &bp, &env, &mut notes);
        assert_eq!(t.style.font_size, 10.0);
        assert_eq!(t.style.font_family, "Arial");
        assert_eq!(notes.into_vec().len(), 1);
    }

    #[test]
    fn words_that_dont_fit_run_on_past_the_box() {
        use scormcraft_core::schema::TextOverflow;
        let style = |body_pr: &str| {
            let src = format!("<p:txBody {NS}>{body_pr}<a:p><a:r><a:t>A title too long for its box</a:t></a:r></a:p></p:txBody>");
            let doc = xml::parse(&src).unwrap();
            let pal = Palette::new(Theme::office(), None);
            let rels = Rels::default();
            let env = TextEnv { pal: &pal, rels: &rels, px_per_pt: 1.0 };
            let bp = BodyProps::merge(&xml::child(doc.root_element(), "bodyPr").into_iter().collect::<Vec<_>>());
            convert(doc.root_element(), &[], &bp, &env, &mut Notes::default()).style.overflow
        };
        assert_eq!(style("<a:bodyPr wrap='square'/>"), Some(TextOverflow::ExpandY), "PowerPoint shows them below the box");
        assert_eq!(style("<a:bodyPr wrap='none'/>"), Some(TextOverflow::Expand), "or on one line past its side");
    }

    #[test]
    fn body_props_merge_in_priority_order() {
        let doc_src = format!("<r {NS}><a:bodyPr anchor='ctr' lIns='0'/><a:bodyPr anchor='b' tIns='10'/></r>");
        let doc = xml::parse(&doc_src).unwrap();
        let nodes: Vec<_> = xml::children(doc.root_element(), "bodyPr").collect();
        let b = BodyProps::merge(&nodes);
        assert_eq!(b.anchor, VerticalAlign::Bottom);
        assert_eq!(b.insets, [0.0, 10.0, 91_440.0, 45_720.0]);
    }

    #[test]
    fn the_html_survives_scormcrafts_text_limits() {
        let (t, _) = run("<a:p><a:r><a:t>x</a:t></a:r></a:p>", "");
        assert!(t.style.font_family.len() < 255);
        assert!(Color::try_from(t.style.color.as_str().to_owned()).is_ok());
    }
}
