//! Fills, outlines and effects: `a:solidFill`, `a:gradFill`, `a:ln`,
//! `a:effectLst`, and the defaults a shape's `p:style` implies.

use scormcraft_core::schema::{Border, BorderStyle, Fill, GradientStop, RadialShape, Shadow};
use scormcraft_core::Color;
use roxmltree::Node;

use crate::color::{Palette, Rgba};
use crate::xml;

/// A fill as read from XML.
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    /// `a:noFill`.
    Nothing,
    Solid(Rgba),
    Gradient { css_angle: f64, radial: bool, stops: Vec<(f64, Rgba)> },
    /// A picture fill, by relationship id in the part it was read from.
    Picture(String),
    /// A pattern fill, approximated by its foreground colour.
    Pattern(Rgba),
}

/// Read the fill among the children of `n` (an `spPr` or `bgPr`), if it
/// sets one. `None` means "not set here".
pub fn read_fill(n: Node, pal: &Palette, ph: Option<Rgba>) -> Option<Paint> {
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "noFill" => return Some(Paint::Nothing),
            "solidFill" => return pal.color_in(c, ph).map(Paint::Solid),
            "gradFill" => return Some(gradient(c, pal, ph)),
            "blipFill" => return xml::child(c, "blip").and_then(|b| xml::rattr(b, "embed")).map(|id| Paint::Picture(id.to_owned())),
            "pattFill" => return xml::child(c, "fgClr").and_then(|f| pal.color_in(f, ph)).map(Paint::Pattern),
            _ => {}
        }
    }
    None
}

fn gradient(n: Node, pal: &Palette, ph: Option<Rgba>) -> Paint {
    let mut stops: Vec<(f64, Rgba)> = n
        .children()
        .find(|c| xml::is(*c, "gsLst"))
        .map(|l| xml::children(l, "gs").filter_map(|gs| Some((xml::num(gs, "pos")? / 100_000.0, pal.color_in(gs, ph)?))).collect())
        .unwrap_or_default();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let radial = xml::child(n, "path").is_some();
    let ooxml_deg = xml::child(n, "lin").and_then(|l| xml::num(l, "ang")).unwrap_or(0.0) / 60_000.0;
    // OOXML 0deg runs left to right and turns clockwise; CSS 90deg does.
    Paint::Gradient { css_angle: (ooxml_deg + 90.0).rem_euclid(360.0), radial, stops }
}

/// A line (`a:ln`) with the properties it sets.
#[derive(Debug, Clone, Default)]
pub struct Line {
    /// EMU.
    pub width: Option<f64>,
    pub paint: Option<Paint>,
    pub dash: Option<BorderStyle>,
    pub arrows: bool,
    /// Arrowheads at the line's start and end.
    pub head: bool,
    pub tail: bool,
}

pub fn read_line(ln: Node, pal: &Palette, ph: Option<Rgba>) -> Line {
    let dash = xml::child(ln, "prstDash").and_then(|d| xml::attr(d, "val")).map(|v| match v {
        "solid" => BorderStyle::Solid,
        "dot" | "sysDot" => BorderStyle::Dotted,
        _ => BorderStyle::Dashed,
    });
    let arrow = |name: &str| xml::child(ln, name).and_then(|e| xml::attr(e, "type")).is_some_and(|t| t != "none");
    Line {
        width: xml::num(ln, "w"),
        paint: read_fill(ln, pal, ph),
        dash,
        arrows: arrow("headEnd") || arrow("tailEnd"),
        head: arrow("headEnd"),
        tail: arrow("tailEnd"),
    }
}

/// Merge lines from several elements, lowest priority first.
pub fn merge_lines(lines: &[Line]) -> Line {
    let mut out = Line::default();
    for l in lines {
        if l.width.is_some() {
            out.width = l.width;
        }
        if l.paint.is_some() {
            out.paint = l.paint.clone();
        }
        if l.dash.is_some() {
            out.dash = l.dash;
        }
        out.arrows |= l.arrows;
        out.head |= l.head;
        out.tail |= l.tail;
    }
    out
}

/// The default width, EMU, of a theme line style by `lnRef idx`.
fn style_line_width(idx: f64) -> f64 {
    match idx as u32 {
        1 => 6_350.0,
        2 => 12_700.0,
        _ => 19_050.0,
    }
}

/// The fill and line a shape's `p:style` implies, as the lowest-priority
/// entries of the chain.
pub fn style_defaults(style: Node, pal: &Palette) -> (Option<Paint>, Line) {
    let reference = |name: &str| xml::child(style, name);
    let fill = reference("fillRef").map(|r| match (xml::num(r, "idx").unwrap_or(0.0), pal.color_in(r, None)) {
        (i, Some(c)) if i > 0.0 => Paint::Solid(c),
        _ => Paint::Nothing,
    });
    let line = reference("lnRef")
        .map(|r| match (xml::num(r, "idx").unwrap_or(0.0), pal.color_in(r, None)) {
            (i, Some(c)) if i > 0.0 => Line { width: Some(style_line_width(i)), paint: Some(Paint::Solid(c)), ..Line::default() },
            _ => Line { paint: Some(Paint::Nothing), ..Line::default() },
        })
        .unwrap_or_default();
    (fill, line)
}

/// A drop shadow from `a:effectLst`, in stage pixels.
pub fn read_shadow(effects: Node, pal: &Palette, k: f64) -> Option<Shadow> {
    let s = xml::child(effects, "outerShdw")?;
    let dist = xml::num(s, "dist").unwrap_or(0.0) * k;
    let dir = xml::num(s, "dir").unwrap_or(0.0) / 60_000.0;
    let (sin, cos) = dir.to_radians().sin_cos();
    let color = pal.color_in(s, None).unwrap_or(Rgba { r: 0, g: 0, b: 0, a: 0.4 });
    Some(Shadow {
        offset_x: (dist * cos).clamp(-200.0, 200.0),
        offset_y: (dist * sin).clamp(-200.0, 200.0),
        blur: (xml::num(s, "blurRad").unwrap_or(0.0) * k).clamp(0.0, 200.0),
        spread: 0.0,
        color: Color::try_from(color.css()).ok()?,
        inset: false,
    })
}

/// A SCORMCraft fill for a gradient paint; `None` for other paints.
pub fn gradient_fill(p: &Paint) -> Option<Fill> {
    let Paint::Gradient { css_angle, radial, stops } = p else { return None };
    let stops: Vec<GradientStop> = stops
        .iter()
        .filter_map(|(o, c)| Some(GradientStop { color: Color::try_from(c.css()).ok()?, offset: o.clamp(0.0, 1.0) }))
        .collect();
    if stops.len() < 2 {
        return None;
    }
    Some(if *radial {
        Fill::RadialGradient { shape: RadialShape::default(), stops }
    } else {
        Fill::LinearGradient { angle: *css_angle, stops }
    })
}

/// The colour that stands in for a paint where only one colour fits.
pub fn flat_color(p: &Paint) -> Option<Rgba> {
    match p {
        Paint::Solid(c) | Paint::Pattern(c) => Some(*c),
        Paint::Gradient { stops, .. } => stops.first().map(|s| s.1),
        Paint::Nothing | Paint::Picture(_) => None,
    }
}

/// A border for a line: `None` when the line is absent or invisible.
pub fn border(line: &Line, k: f64, radius: f64) -> Option<Border> {
    let color = line.paint.as_ref().and_then(flat_color)?;
    let width = (line.width.unwrap_or(9_525.0) * k).clamp(1.0, 100.0);
    Some(Border { width, color: Color::try_from(color.css()).ok()?, style: line.dash.unwrap_or(BorderStyle::Solid), radius: radius.clamp(0.0, 1000.0), radii: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Theme;

    const NS: &str = "xmlns:a='http://schemas.openxmlformats.org/drawingml/2006/main' xmlns:p='http://schemas.openxmlformats.org/presentationml/2006/main' xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'";

    fn pal() -> Palette {
        Palette::new(Theme::office(), None)
    }

    fn fill(inner: &str) -> Option<Paint> {
        let doc_src = format!("<p {NS}>{inner}</p>");
        let doc = xml::parse(&doc_src).unwrap();
        read_fill(doc.root_element(), &pal(), None)
    }

    #[test]
    fn fills() {
        assert_eq!(fill("<a:noFill/>"), Some(Paint::Nothing));
        assert_eq!(fill("<a:solidFill><a:schemeClr val='accent1'/></a:solidFill>"), Some(Paint::Solid(Rgba::from_hex("4472C4").unwrap())));
        assert_eq!(fill("<a:blipFill><a:blip r:embed='rId9'/></a:blipFill>"), Some(Paint::Picture("rId9".into())));
        assert_eq!(fill("<a:ln/>"), None);
        let g = fill("<a:gradFill><a:gsLst><a:gs pos='100000'><a:srgbClr val='0000FF'/></a:gs><a:gs pos='0'><a:srgbClr val='FF0000'/></a:gs></a:gsLst><a:lin ang='5400000'/></a:gradFill>").unwrap();
        let Paint::Gradient { css_angle, stops, .. } = &g else { panic!("{g:?}") };
        assert_eq!(*css_angle, 180.0, "top to bottom");
        assert_eq!(stops[0].0, 0.0);
        assert!(matches!(gradient_fill(&g), Some(Fill::LinearGradient { .. })));
    }

    #[test]
    fn lines_merge_by_property() {
        let doc_src = format!("<p {NS}><a:ln w='25400'><a:prstDash val='dash'/><a:tailEnd type='triangle'/></a:ln><a:ln><a:solidFill><a:srgbClr val='00FF00'/></a:solidFill></a:ln></p>");
        let doc = xml::parse(&doc_src).unwrap();
        let lines: Vec<Line> = xml::children(doc.root_element(), "ln").map(|n| read_line(n, &pal(), None)).collect();
        let m = merge_lines(&lines);
        assert_eq!(m.width, Some(25400.0));
        assert_eq!(m.dash, Some(BorderStyle::Dashed));
        assert!(m.arrows);
        let b = border(&m, 1.0 / 9525.0, 4.0).unwrap();
        assert!((b.width - 2.667).abs() < 0.01);
        assert_eq!((b.color.as_str(), b.radius), ("#00ff00", 4.0));
    }

    #[test]
    fn style_references_give_defaults() {
        let doc_src = format!("<p:style {NS}><a:lnRef idx='2'><a:schemeClr val='accent2'/></a:lnRef><a:fillRef idx='1'><a:schemeClr val='accent1'/></a:fillRef></p:style>");
        let doc = xml::parse(&doc_src).unwrap();
        let (fill, line) = style_defaults(doc.root_element(), &pal());
        assert_eq!(fill, Some(Paint::Solid(Rgba::from_hex("4472C4").unwrap())));
        assert_eq!(line.width, Some(12_700.0));
        let doc_src = format!("<p:style {NS}><a:lnRef idx='0'><a:schemeClr val='accent2'/></a:lnRef><a:fillRef idx='0'><a:schemeClr val='accent1'/></a:fillRef></p:style>");
        let doc = xml::parse(&doc_src).unwrap();
        let (fill, line) = style_defaults(doc.root_element(), &pal());
        assert_eq!(fill, Some(Paint::Nothing));
        assert_eq!(line.paint, Some(Paint::Nothing));
    }

    #[test]
    fn shadows_are_in_stage_pixels() {
        let doc_src = format!("<a:effectLst {NS}><a:outerShdw blurRad='95250' dist='190500' dir='5400000'><a:srgbClr val='000000'><a:alpha val='40000'/></a:srgbClr></a:outerShdw></a:effectLst>");
        let doc = xml::parse(&doc_src).unwrap();
        let s = read_shadow(doc.root_element(), &pal(), 1.0 / 9525.0).unwrap();
        assert_eq!((s.blur, s.offset_x.round(), s.offset_y.round()), (10.0, 0.0, 20.0));
        assert_eq!(s.color.as_str(), "rgba(0, 0, 0, 0.400)");
    }
}
