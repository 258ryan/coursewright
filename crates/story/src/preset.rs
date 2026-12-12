//! Storyline's preset shapes (parallelogram, star, callouts ...) as SVG paths.
//!
//! SCORMCraft draws a handful of shapes with CSS; these others become an SVG
//! path, in the pixels of the block that holds them. A callout's tail can lie
//! outside the object's own rectangle, so an outline says how far the block
//! must grow on each side to hold it.

use roxmltree::Node;

use crate::xml::{child, num};

/// A shape's outline and the room it needs around the object's rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    /// SVG path data, in pixels from the top left of the grown block.
    pub d: String,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// Rounded corners round by a sixth of the short side, as in OOXML.
const ROUND: f64 = 1.0 / 6.0;
/// Where a callout's tail points when the file does not say, as fractions of
/// the object's size from its top left.
const DEFAULT_TIP: (f64, f64) = (0.2917, 1.125);
/// A tail reaches at most this many object sizes away.
const MAX_TIP: f64 = 5.0;

/// Tags that have an outline here.
pub fn is_preset(tag: &str) -> bool {
    matches!(
        tag,
        "parallelogram"
            | "trapezoid"
            | "diamond"
            | "pentagon"
            | "hexagon"
            | "octagon"
            | "plus"
            | "chevron"
            | "homePlate"
            | "star"
            | "roundSameSideCorner"
            | "rectCallout"
            | "roundRectCallout"
            | "ovalCallout"
    ) || !matches!(tag, "rect" | "roundRect" | "oval" | "ellipse" | "triangle" | "rightTriangle" | "line") && scormcraft_shapes::known(tag)
}

/// The outline of a `w` by `h` object, or `None` for a tag with none.
pub fn outline(node: Node, tag: &str, w: f64, h: f64) -> Option<Outline> {
    let ss = w.min(h);
    let poly = |pts: &[(f64, f64)]| Some(plain(polygon(pts)));
    match tag {
        "parallelogram" => {
            let o = (ss * 0.25).min(w / 2.0);
            poly(&[(o, 0.0), (w, 0.0), (w - o, h), (0.0, h)])
        }
        "trapezoid" => {
            let o = (ss * 0.25).min(w / 2.0);
            poly(&[(0.0, h), (o, 0.0), (w - o, 0.0), (w, h)])
        }
        "diamond" => poly(&[(w / 2.0, 0.0), (w, h / 2.0), (w / 2.0, h), (0.0, h / 2.0)]),
        "pentagon" => poly(&[(w / 2.0, 0.0), (w, 0.381 * h), (0.809 * w, h), (0.191 * w, h), (0.0, 0.381 * h)]),
        "hexagon" => {
            let o = (ss * 0.25).min(w / 2.0);
            poly(&[(0.0, h / 2.0), (o, 0.0), (w - o, 0.0), (w, h / 2.0), (w - o, h), (o, h)])
        }
        "octagon" => {
            let o = ss * 0.29289;
            poly(&[(0.0, o), (o, 0.0), (w - o, 0.0), (w, o), (w, h - o), (w - o, h), (o, h), (0.0, h - o)])
        }
        "plus" => {
            let o = ss * 0.25;
            poly(&[(o, 0.0), (w - o, 0.0), (w - o, o), (w, o), (w, h - o), (w - o, h - o), (w - o, h), (o, h), (o, h - o), (0.0, h - o), (0.0, o), (o, o)])
        }
        "chevron" => {
            let o = (ss * 0.5).min(w);
            poly(&[(0.0, 0.0), (w - o, 0.0), (w, h / 2.0), (w - o, h), (0.0, h), (o, h / 2.0)])
        }
        "homePlate" => {
            let o = (ss * 0.5).min(w);
            poly(&[(0.0, 0.0), (w - o, 0.0), (w, h / 2.0), (w - o, h), (0.0, h)])
        }
        "star" => Some(plain(star(w, h))),
        "roundSameSideCorner" => {
            let r = (ss * ROUND).min(w / 2.0).min(h);
            Some(plain(format!(
                "M0 {y} A{r} {r} 0 0 1 {r} 0 L{x} 0 A{r} {r} 0 0 1 {w} {y} L{w} {h} L0 {h} Z",
                r = n(r),
                x = n(w - r),
                y = n(r),
                w = n(w),
                h = n(h)
            )))
        }
        "rectCallout" => Some(callout(node, tag, w, h, 0.0, false)),
        "roundRectCallout" => Some(callout(node, tag, w, h, (ss * ROUND).min(w / 2.0).min(h / 2.0), false)),
        "ovalCallout" => Some(callout(node, tag, w, h, 0.0, true)),
        _ if is_preset(tag) => scormcraft_shapes::outline(tag, w, h).map(plain),
        _ => None,
    }
}

fn plain(d: String) -> Outline {
    Outline { d, left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 }
}

fn n(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").unwrap_or(&s).to_owned()
}

fn polygon(pts: &[(f64, f64)]) -> String {
    let mut d = String::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        d.push_str(&format!("{}{} {}", if i == 0 { "M" } else { "L" }, n(*x), n(*y)));
    }
    d.push('Z');
    d
}

/// A five-point star filling its box.
fn star(w: f64, h: f64) -> String {
    let inner = 0.382;
    let pts: Vec<(f64, f64)> = (0..10)
        .map(|i| {
            let a = (-90.0 + 36.0 * i as f64).to_radians();
            let r = if i % 2 == 0 { 1.0 } else { inner };
            (r * a.cos(), r * a.sin())
        })
        .collect();
    let (x0, x1) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
    let (y0, y1) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
    let scaled: Vec<(f64, f64)> = pts.iter().map(|p| ((p.0 - x0) / (x1 - x0) * w, (p.1 - y0) / (y1 - y0) * h)).collect();
    polygon(&scaled)
}

/// A callout: the body with a tail to the point the file names (`v`, as
/// fractions of the object's size), else the default below left.
fn callout(node: Node, tag: &str, w: f64, h: f64, r: f64, oval: bool) -> Outline {
    let (fx, fy) = child(node, "prstGeom")
        .and_then(|g| child(g, tag))
        .and_then(|c| child(c, "v"))
        .and_then(|v| Some((num(v, "x")?, num(v, "y")?)))
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .unwrap_or(DEFAULT_TIP);
    let (tx, ty) = (fx.clamp(-MAX_TIP, MAX_TIP + 1.0) * w, fy.clamp(-MAX_TIP, MAX_TIP + 1.0) * h);
    let (left, top) = ((-tx).max(0.0), (-ty).max(0.0));
    let (right, bottom) = ((tx - w).max(0.0), (ty - h).max(0.0));
    let (tip_x, tip_y) = (tx + left, ty + top);
    let at = |x: f64, y: f64| format!("{} {}", n(x + left), n(y + top));
    let d = if oval {
        let (cx, cy, rx, ry) = (w / 2.0, h / 2.0, w / 2.0, h / 2.0);
        let angle = ((ty - cy) / ry).atan2((tx - cx) / rx);
        let spread = 0.3;
        let on = |a: f64| at(cx + rx * a.cos(), cy + ry * a.sin());
        format!("M{} A{} {} 0 1 1 {} L{} {}Z", on(angle + spread), n(rx), n(ry), on(angle - spread), n(tip_x), n(tip_y))
    } else {
        rect_callout(w, h, r, (tx, ty), &at)
    };
    Outline { d, left, top, right, bottom }
}

/// A rectangle (with round corners of radius `r`) whose tail leaves the side
/// the tip is nearest, over the part of the side OOXML uses.
fn rect_callout(w: f64, h: f64, r: f64, (tx, ty): (f64, f64), at: &dyn Fn(f64, f64) -> String) -> String {
    #[derive(PartialEq)]
    enum Side {
        Top,
        Right,
        Bottom,
        Left,
    }
    let (dx, dy) = (tx - w / 2.0, ty - h / 2.0);
    let side = if dy.abs() * w > dx.abs() * h {
        if dy < 0.0 { Side::Top } else { Side::Bottom }
    } else if dx < 0.0 {
        Side::Left
    } else {
        Side::Right
    };
    let (x1, x2) = if dx > 0.0 { (w * 7.0 / 12.0, w * 10.0 / 12.0) } else { (w * 2.0 / 12.0, w * 5.0 / 12.0) };
    let (y1, y2) = if dy > 0.0 { (h * 7.0 / 12.0, h * 10.0 / 12.0) } else { (h * 2.0 / 12.0, h * 5.0 / 12.0) };
    let corner = |x: f64, y: f64| if r > 0.0 { format!("A{0} {0} 0 0 1 {1}", n(r), at(x, y)) } else { format!("L{}", at(x, y)) };
    let mut d = format!("M{}", at(r, 0.0));
    if side == Side::Top {
        d.push_str(&format!("L{}L{}L{}", at(x1, 0.0), at(tx, ty), at(x2, 0.0)));
    }
    d.push_str(&format!("L{}{}", at(w - r, 0.0), corner(w, r)));
    if side == Side::Right {
        d.push_str(&format!("L{}L{}L{}", at(w, y1), at(tx, ty), at(w, y2)));
    }
    d.push_str(&format!("L{}{}", at(w, h - r), corner(w - r, h)));
    if side == Side::Bottom {
        d.push_str(&format!("L{}L{}L{}", at(x2, h), at(tx, ty), at(x1, h)));
    }
    d.push_str(&format!("L{}{}", at(r, h), corner(0.0, h - r)));
    if side == Side::Left {
        d.push_str(&format!("L{}L{}L{}", at(0.0, y2), at(tx, ty), at(0.0, y1)));
    }
    d.push_str(&format!("L{}{}Z", at(0.0, r), corner(r, 0.0)));
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(xml: &str) -> roxmltree::Document<'_> {
        roxmltree::Document::parse(xml).unwrap()
    }

    #[test]
    fn plain_shapes_fill_their_box_and_need_no_room() {
        let d = doc("<x/>");
        for tag in ["parallelogram", "trapezoid", "diamond", "pentagon", "hexagon", "octagon", "plus", "chevron", "homePlate", "star", "roundSameSideCorner"] {
            let o = outline(d.root_element(), tag, 100.0, 60.0).unwrap_or_else(|| panic!("{tag}"));
            assert!(o.d.starts_with('M') && o.d.ends_with('Z'), "{tag}: {}", o.d);
            assert_eq!((o.left, o.top, o.right, o.bottom), (0.0, 0.0, 0.0, 0.0), "{tag}");
        }
        assert!(outline(d.root_element(), "mystery", 10.0, 10.0).is_none());
    }

    #[test]
    fn a_parallelogram_slants_by_a_quarter_of_its_short_side() {
        let d = doc("<x/>");
        assert_eq!(outline(d.root_element(), "parallelogram", 100.0, 40.0).unwrap().d, "M10 0L100 0L90 40L0 40Z");
    }

    #[test]
    fn a_star_touches_all_four_sides() {
        let d = doc("<x/>");
        let o = outline(d.root_element(), "star", 100.0, 100.0).unwrap();
        assert!(o.d.starts_with("M50 0L") && o.d.contains("100 "), "{}", o.d);
    }

    #[test]
    fn a_callout_grows_to_hold_its_tail() {
        let d = doc(r#"<roundRectCallout><prstGeom><roundRectCallout><v x="0.8" y="1.25"/></roundRectCallout></prstGeom></roundRectCallout>"#);
        let o = outline(d.root_element(), "roundRectCallout", 200.0, 100.0).unwrap();
        assert_eq!((o.left, o.top, o.right, o.bottom), (0.0, 0.0, 0.0, 25.0));
        // The tail leaves the bottom edge and ends at the tip.
        assert!(o.d.contains("L160 125L"), "{}", o.d);
        let left = doc(r#"<rectCallout><prstGeom><rectCallout><v x="-0.5" y="0.5"/></rectCallout></prstGeom></rectCallout>"#);
        let o = outline(left.root_element(), "rectCallout", 200.0, 100.0).unwrap();
        assert_eq!((o.left, o.right, o.bottom), (100.0, 0.0, 0.0));
        assert!(!o.d.contains('A'), "square corners have no arcs: {}", o.d);
    }

    #[test]
    fn a_callout_with_no_tip_uses_the_default_below_left() {
        let d = doc("<x/>");
        let o = outline(d.root_element(), "ovalCallout", 100.0, 100.0).unwrap();
        assert!(o.bottom > 0.0 && o.top == 0.0 && o.d.contains(" A50 50 0 1 1 "), "{o:?}");
    }
}
