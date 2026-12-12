//! Charts are redrawn as SVG from the values PowerPoint caches in the chart
//! part. Column, bar, line, area, pie and doughnut charts are drawn; other
//! kinds, and charts mixing kinds, are left to the caller.
//!
//! The drawing keeps the data, series names, colours set on the series and
//! the title. It does not copy PowerPoint's chart styling.

use std::fmt::Write as _;

use roxmltree::Node;

use crate::color::Palette;
use crate::paint::{self, Paint};
use crate::xml;

const MAX_SERIES: usize = 24;
const MAX_POINTS: usize = 200;
const ACCENTS: [&str; 6] = ["accent1", "accent2", "accent3", "accent4", "accent5", "accent6"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grouping {
    Side,
    Stacked,
    Percent,
}

#[derive(Debug)]
pub struct Series {
    pub name: String,
    /// `None` where the deck has no value for a category.
    pub values: Vec<Option<f64>>,
    pub color: String,
    /// Colours of single points (pie slices).
    pub point_colors: Vec<(usize, String)>,
}

#[derive(Debug)]
pub struct Chart {
    pub kind: Kind,
    pub grouping: Grouping,
    pub title: Option<String>,
    pub categories: Vec<String>,
    pub series: Vec<Series>,
    pub legend: bool,
}

fn val<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    xml::child(n, name).and_then(|c| xml::attr(c, "val"))
}

/// The cached points under `n` (`c:cat`, `c:val` or `c:tx`), by index.
fn points(n: Option<Node>) -> Vec<(usize, String)> {
    let Some(n) = n else { return Vec::new() };
    xml::descendants(n, "pt")
        .filter_map(|pt| Some((xml::num(pt, "idx")? as usize, xml::child(pt, "v").map(xml::text_of)?)))
        .filter(|(i, _)| *i < MAX_POINTS)
        .collect()
}

fn text_of_rich(n: Node) -> Option<String> {
    let t: String = xml::descendants(n, "t").map(xml::text_of).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

fn fill_css(n: Node, pal: &Palette) -> Option<String> {
    let sppr = xml::child(n, "spPr")?;
    let paint = paint::read_fill(sppr, pal, None).filter(|p| *p != Paint::Nothing).or_else(|| {
        // Line charts colour the series on its outline.
        xml::child(sppr, "ln").and_then(|ln| paint::read_fill(ln, pal, None))
    })?;
    paint::flat_color(&paint).map(|c| c.css())
}

fn accent(pal: &Palette, i: usize) -> String {
    let src = format!("<a:solidFill xmlns:a='a'><a:schemeClr val='{}'/></a:solidFill>", ACCENTS[i % ACCENTS.len()]);
    xml::parse(&src).ok().and_then(|d| pal.color_in(d.root_element(), None)).map_or_else(|| "#4472c4".into(), |c| c.css())
}

/// Read a `c:chartSpace`. `None` when the chart cannot be drawn faithfully
/// enough: another kind, mixed kinds, no cached values or too much data.
pub fn read(root: Node, pal: &Palette) -> Option<Chart> {
    let chart = xml::find(root, "chart")?;
    let area = xml::child(chart, "plotArea")?;
    let mut plots = area.children().filter(|c| c.is_element() && c.tag_name().name().ends_with("Chart"));
    let plot = plots.next()?;
    if plots.next().is_some() {
        return None;
    }
    let kind = match plot.tag_name().name() {
        "barChart" if val(plot, "barDir") == Some("bar") => Kind::Bar,
        "barChart" => Kind::Column,
        "lineChart" => Kind::Line,
        "areaChart" => Kind::Area,
        "pieChart" => Kind::Pie,
        "doughnutChart" => Kind::Doughnut,
        _ => return None,
    };
    let grouping = match val(plot, "grouping") {
        Some("stacked") => Grouping::Stacked,
        Some("percentStacked") => Grouping::Percent,
        _ => Grouping::Side,
    };
    let mut categories: Vec<String> = Vec::new();
    let mut series = Vec::new();
    for ser in xml::children(plot, "ser") {
        if series.len() == MAX_SERIES {
            return None;
        }
        let cats = points(xml::child(ser, "cat"));
        let vals = points(xml::child(ser, "val"));
        let len = cats.iter().chain(&vals).map(|(i, _)| i + 1).max().unwrap_or(0).max(categories.len());
        categories.resize(len, String::new());
        for (i, c) in cats {
            categories[i] = c;
        }
        let mut values = vec![None; len];
        for (i, v) in vals {
            values[i] = v.trim().parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 1e15);
        }
        let name = points(xml::child(ser, "tx")).into_iter().next().map(|(_, v)| v).unwrap_or_else(|| format!("Series {}", series.len() + 1));
        let color = fill_css(ser, pal).unwrap_or_else(|| accent(pal, series.len()));
        let point_colors = xml::children(ser, "dPt").filter_map(|p| Some((val(p, "idx")?.parse().ok()?, fill_css(p, pal)?))).collect();
        series.push(Series { name, values, color, point_colors });
    }
    for s in &mut series {
        s.values.resize(categories.len(), None);
    }
    if series.iter().all(|s| s.values.iter().all(Option::is_none)) {
        return None;
    }
    let title = xml::child(chart, "title").and_then(text_of_rich);
    Some(Chart { kind, grouping, title, categories, series, legend: xml::child(chart, "legend").is_some() })
}

// -- drawing ------------------------------------------------------------------------

fn esc(s: &str) -> String {
    let short: String = s.chars().filter(|c| !c.is_control()).take(60).collect();
    short.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn number(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// A round step giving about five gridlines.
fn step(range: f64) -> f64 {
    let raw = range / 5.0;
    let mag = 10f64.powf(raw.log10().floor());
    let n = raw / mag;
    mag * if n <= 1.0 { 1.0 } else if n <= 2.0 { 2.0 } else if n <= 5.0 { 5.0 } else { 10.0 }
}

struct Svg {
    out: String,
    font: f64,
    ink: String,
}

impl Svg {
    fn text(&mut self, x: f64, y: f64, anchor: &str, size: f64, text: &str) {
        let _ = write!(self.out, "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" font-size=\"{size:.1}\" fill=\"{}\">{}</text>", self.ink, esc(text));
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: &str) {
        let _ = write!(self.out, "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{fill}\"/>");
    }

    fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
        let _ = write!(self.out, "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{}\" stroke-opacity=\"0.2\"/>", self.ink);
    }
}

/// The chart as an SVG document `w` by `h` pixels, with text in `ink`.
pub fn draw(c: &Chart, w: f64, h: f64, ink: &str) -> String {
    let (w, h) = (w.max(40.0), h.max(40.0));
    let font = (h / 28.0).clamp(9.0, 18.0);
    let mut s = Svg { out: format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\" font-family=\"sans-serif\">"), font, ink: ink.to_owned() };
    let pie = matches!(c.kind, Kind::Pie | Kind::Doughnut);
    let mut top = font * 0.8;
    if let Some(t) = &c.title {
        s.text(w / 2.0, top + font, "middle", font * 1.3, t);
        top += font * 2.2;
    }
    let mut bottom = h - font * 0.5;
    if c.legend {
        // A pie's legend names its slices; other charts' name their series.
        let items: Vec<(&str, String)> = if pie {
            c.categories.iter().enumerate().map(|(i, n)| (n.as_str(), slice_color(&c.series[0], i))).collect()
        } else {
            c.series.iter().map(|x| (x.name.as_str(), x.color.clone())).collect()
        };
        let widths: Vec<f64> = items.iter().map(|(n, _)| font * (2.2 + 0.55 * n.chars().count().min(60) as f64)).collect();
        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        let mut used = 0.0;
        for (i, wd) in widths.iter().enumerate() {
            if used + wd > w && !rows[rows.len() - 1].is_empty() {
                rows.push(Vec::new());
                used = 0.0;
            }
            used += wd;
            rows.last_mut().expect("one row").push(i);
        }
        rows.truncate(4);
        bottom -= rows.len() as f64 * font * 1.5;
        for (r, row) in rows.iter().enumerate() {
            let mut x = (w - row.iter().map(|&i| widths[i]).sum::<f64>()).max(0.0) / 2.0;
            let y = bottom + font * (1.2 + 1.5 * r as f64);
            for &i in row {
                s.rect(x, y - font * 0.75, font * 0.8, font * 0.8, &items[i].1);
                s.text(x + font * 1.2, y, "start", font, items[i].0);
                x += widths[i];
            }
        }
    }
    if pie {
        draw_pie(&mut s, c, w, top, bottom);
    } else {
        draw_axes(&mut s, c, w, top, bottom);
    }
    s.out.push_str("</svg>");
    s.out
}

fn slice_color(s: &Series, i: usize) -> String {
    const CYCLE: [&str; 6] = ["#4472c4", "#ed7d31", "#a5a5a5", "#ffc000", "#5b9bd5", "#70ad47"];
    s.point_colors.iter().find(|(p, _)| *p == i).map_or_else(|| CYCLE[i % CYCLE.len()].into(), |(_, c)| c.clone())
}

fn draw_pie(s: &mut Svg, c: &Chart, w: f64, top: f64, bottom: f64) {
    let series = &c.series[0];
    let total: f64 = series.values.iter().flatten().filter(|v| **v > 0.0).sum();
    if total <= 0.0 {
        return;
    }
    let (cx, cy) = (w / 2.0, (top + bottom) / 2.0);
    let r = ((bottom - top) / 2.0).min(w / 2.0 - s.font).max(5.0);
    let inner = if c.kind == Kind::Doughnut { r * 0.55 } else { 0.0 };
    let at = |a: f64, r: f64| (cx + r * a.sin(), cy - r * a.cos());
    let mut from = 0.0_f64;
    for (i, v) in series.values.iter().enumerate() {
        let Some(v) = v.filter(|v| *v > 0.0) else { continue };
        // A full circle cannot be one arc: stop just short of it.
        let sweep = (v / total * std::f64::consts::TAU).min(std::f64::consts::TAU - 0.0001);
        let to = from + sweep;
        let large = u8::from(sweep > std::f64::consts::PI);
        let (a, b) = (at(from, r), at(to, r));
        let mut d = format!("M{:.2} {:.2} A{r:.2} {r:.2} 0 {large} 1 {:.2} {:.2}", a.0, a.1, b.0, b.1);
        if inner > 0.0 {
            let (e, f) = (at(to, inner), at(from, inner));
            let _ = write!(d, " L{:.2} {:.2} A{inner:.2} {inner:.2} 0 {large} 0 {:.2} {:.2} Z", e.0, e.1, f.0, f.1);
        } else {
            let _ = write!(d, " L{cx:.2} {cy:.2} Z");
        }
        let _ = write!(s.out, "<path d=\"{d}\" fill=\"{}\" stroke=\"#ffffff\"/>", slice_color(series, i));
        let mid = from + sweep / 2.0;
        if sweep > 0.35 {
            let p = at(mid, if inner > 0.0 { (r + inner) / 2.0 } else { r * 0.65 });
            let _ = write!(s.out, "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"{:.1}\" fill=\"#ffffff\">{:.0}%</text>", p.0, p.1 + s.font * 0.35, s.font, v / total * 100.0);
        }
        from = to;
    }
}

fn draw_axes(s: &mut Svg, c: &Chart, w: f64, top: f64, bottom: f64) {
    let font = s.font;
    let n = c.categories.len().max(1);
    let stacked = c.grouping != Grouping::Side;
    // Percent stacking shows each value as its share of the category.
    let totals: Vec<f64> = (0..n).map(|i| c.series.iter().filter_map(|x| x.values.get(i).copied().flatten()).map(f64::abs).sum()).collect();
    let value = |series: usize, i: usize| -> Option<f64> {
        let v = c.series[series].values[i]?;
        if c.grouping == Grouping::Percent {
            (totals[i] > 0.0).then(|| v / totals[i] * 100.0)
        } else {
            Some(v)
        }
    };
    let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
    for i in 0..n {
        let (mut up, mut down) = (0.0, 0.0);
        for k in 0..c.series.len() {
            let Some(v) = value(k, i) else { continue };
            if stacked {
                if v >= 0.0 { up += v } else { down += v }
                hi = hi.max(up);
                lo = lo.min(down);
            } else {
                hi = hi.max(v);
                lo = lo.min(v);
            }
        }
    }
    if hi - lo <= 0.0 {
        hi = 1.0;
    }
    let tick = step(hi - lo);
    let (lo, hi) = ((lo / tick).floor() * tick, (hi / tick).ceil() * tick);
    let flip = c.kind == Kind::Bar;
    let longest = c.categories.iter().map(|x| x.chars().count().min(24)).max().unwrap_or(0) as f64;
    let left = if flip { (longest * font * 0.55 + font).min(w * 0.35) } else { font * 3.5 };
    let right = w - font;
    let base = bottom - font * 1.6;
    // Where a value sits along the value axis.
    let pos = |v: f64| if flip { left + (v - lo) / (hi - lo) * (right - left) } else { base - (v - lo) / (hi - lo) * (base - top) };

    let count = ((hi - lo) / tick).round() as usize;
    for t in 0..=count.min(20) {
        let v = lo + tick * t as f64;
        let label = if c.grouping == Grouping::Percent { format!("{}%", number(v)) } else { number(v) };
        if flip {
            s.line(pos(v), top, pos(v), base);
            s.text(pos(v), base + font * 1.2, "middle", font, &label);
        } else {
            s.line(left, pos(v), right, pos(v));
            s.text(left - font * 0.4, pos(v) + font * 0.35, "end", font, &label);
        }
    }
    let band = if flip { (base - top) / n as f64 } else { (right - left) / n as f64 };
    // Bars list the first category at the bottom, as PowerPoint does.
    let middle = |i: usize| if flip { base - band * (i as f64 + 0.5) } else { left + band * (i as f64 + 0.5) };
    let every = (n as f64 * longest * font * 0.55 / (right - left).max(1.0)).ceil().max(1.0) as usize;
    for (i, name) in c.categories.iter().enumerate() {
        let name: String = name.chars().take(24).collect();
        if flip {
            s.text(left - font * 0.4, middle(i) + font * 0.35, "end", font, &name);
        } else if i % every == 0 {
            s.text(middle(i), base + font * 1.3, "middle", font, &name);
        }
    }

    match c.kind {
        Kind::Column | Kind::Bar => {
            let group = band * 0.7;
            let each = if stacked { group } else { group / c.series.len() as f64 };
            for i in 0..n {
                let (mut up, mut down) = (0.0, 0.0);
                for (k, series) in c.series.iter().enumerate() {
                    let Some(v) = value(k, i) else { continue };
                    let (from, to) = if !stacked {
                        (0.0, v)
                    } else if v >= 0.0 {
                        up += v;
                        (up - v, up)
                    } else {
                        down += v;
                        (down - v, down)
                    };
                    let (a, b) = (pos(from), pos(to));
                    let slot = if stacked { 0.0 } else { k as f64 * each };
                    if flip {
                        s.rect(a.min(b), middle(i) + group / 2.0 - slot - each, (a - b).abs(), each, &series.color);
                    } else {
                        s.rect(middle(i) - group / 2.0 + slot, a.min(b), each, (a - b).abs(), &series.color);
                    }
                }
            }
        }
        _ => {
            let mut under = vec![0.0; n];
            let mut shapes = Vec::new();
            for (k, series) in c.series.iter().enumerate() {
                let mut line = Vec::new();
                let mut floor = Vec::new();
                for (i, total) in under.iter_mut().enumerate() {
                    let Some(v) = value(k, i) else { continue };
                    let from = if stacked { *total } else { 0.0 };
                    let to = from + v;
                    *total = to;
                    line.push(format!("{:.1},{:.1}", middle(i), pos(to)));
                    floor.push(format!("{:.1},{:.1}", middle(i), pos(from)));
                }
                if c.kind == Kind::Area {
                    floor.reverse();
                    shapes.push(format!("<polygon points=\"{} {}\" fill=\"{}\" fill-opacity=\"0.75\"/>", line.join(" "), floor.join(" "), series.color));
                } else {
                    shapes.push(format!("<polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{:.1}\"/>", line.join(" "), series.color, font / 5.0));
                }
            }
            // Overlapping areas: the first series is drawn last, so it shows.
            if c.kind == Kind::Area && !stacked {
                shapes.reverse();
            }
            s.out.extend(shapes);
        }
    }
}
