//! Positions and preset geometry.
//!
//! PowerPoint places shapes in EMU (914400 to the inch, 9525 to a CSS
//! pixel at 96 dpi). SCORMCraft places blocks in stage pixels. The importer
//! fixes the stage width at [`STAGE_WIDTH`] and scales every length by the
//! same factor, so a 13.33in slide lands 1:1 on a 1280px stage, a 10in
//! slide is enlarged by 1.33, and the slide's own aspect ratio is kept
//! (a 4:3 deck becomes a 1280x960 stage rather than being letterboxed).

use scormcraft_core::schema::ShapeKind;
use roxmltree::Node;

use crate::xml;

/// EMU per CSS pixel at 96 dpi.
pub const EMU_PER_PX: f64 = 9525.0;
/// Stage width every deck is scaled to.
pub const STAGE_WIDTH: f64 = 1280.0;

/// A shape's `a:xfrm`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xfrm {
    pub x: f64,
    pub y: f64,
    pub cx: f64,
    pub cy: f64,
    /// Degrees clockwise, 0..360.
    pub rot: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    /// A group's child coordinate space: origin and extent.
    pub child: Option<(f64, f64, f64, f64)>,
}

impl Xfrm {
    /// Read an `a:xfrm` / `p:xfrm` element.
    pub fn read(n: Node) -> Option<Xfrm> {
        let off = xml::child(n, "off")?;
        let ext = xml::child(n, "ext")?;
        let child = xml::child(n, "chOff").zip(xml::child(n, "chExt")).and_then(|(o, e)| Some((xml::num(o, "x")?, xml::num(o, "y")?, xml::num(e, "cx")?, xml::num(e, "cy")?)));
        Some(Xfrm {
            x: xml::num(off, "x")?,
            y: xml::num(off, "y")?,
            cx: xml::num(ext, "cx")?.max(0.0),
            cy: xml::num(ext, "cy")?.max(0.0),
            rot: normalize_degrees(xml::num(n, "rot").unwrap_or(0.0) / 60_000.0),
            flip_h: xml::flag(n, "flipH").unwrap_or(false),
            flip_v: xml::flag(n, "flipV").unwrap_or(false),
            child,
        })
    }
}

pub fn normalize_degrees(d: f64) -> f64 {
    let r = d.rem_euclid(360.0);
    if r.is_finite() {
        (r * 100.0).round() / 100.0
    } else {
        0.0
    }
}

/// Maps slide (or group child) EMU coordinates to stage pixels.
#[derive(Debug, Clone, Copy)]
pub struct Space {
    /// Pixels added after mapping.
    ox: f64,
    oy: f64,
    /// The child-space origin, EMU.
    cx: f64,
    cy: f64,
    /// Pixels per child-space EMU.
    kx: f64,
    ky: f64,
}

impl Space {
    /// The slide itself: `k` pixels per EMU.
    pub fn slide(k: f64) -> Space {
        Space { ox: 0.0, oy: 0.0, cx: 0.0, cy: 0.0, kx: k, ky: k }
    }

    pub fn point(&self, x: f64, y: f64) -> (f64, f64) {
        (self.ox + (x - self.cx) * self.kx, self.oy + (y - self.cy) * self.ky)
    }

    pub fn len(&self, w: f64, h: f64) -> (f64, f64) {
        (w * self.kx, h * self.ky)
    }

    /// The space a group's children live in. `nested` keeps the group as a
    /// block of its own (children are relative to it); otherwise the
    /// children are flattened into this space.
    pub fn group(&self, g: &Xfrm, nested: bool) -> Space {
        let (gx, gy) = self.point(g.x, g.y);
        let (gw, gh) = self.len(g.cx, g.cy);
        let (ox, oy, cw, ch) = g.child.unwrap_or((g.x, g.y, g.cx, g.cy));
        let kx = if cw > 0.0 { gw / cw } else { self.kx };
        let ky = if ch > 0.0 { gh / ch } else { self.ky };
        let (px, py) = if nested { (0.0, 0.0) } else { (gx, gy) };
        Space { ox: px, oy: py, cx: ox, cy: oy, kx, ky }
    }
}

/// How a preset geometry maps onto SCORMCraft's shape kinds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub kind: ShapeKind,
    /// Corner radius in stage pixels.
    pub radius: f64,
    /// Extra rotation, degrees; the block's box is swapped when it is 90 or 270.
    pub turn: f64,
    pub mirror: bool,
    /// The preset was approximated by a different outline.
    pub approximated: bool,
}

/// Plan a preset geometry. `adj` is the first adjust value (1/100000 of the
/// short side for rounded corners); `w` and `h` are stage pixels.
pub fn plan(prst: &str, adj: Option<f64>, w: f64, h: f64) -> Plan {
    let p = |kind| Plan { kind, radius: 0.0, turn: 0.0, mirror: false, approximated: false };
    match prst {
        "rect" | "flowChartProcess" | "flowChartAlternateProcess" => p(ShapeKind::Rectangle),
        "roundRect" => Plan { radius: (adj.unwrap_or(16_667.0) / 100_000.0).clamp(0.0, 0.5) * w.min(h), ..p(ShapeKind::Rectangle) },
        "ellipse" | "flowChartConnector" => p(ShapeKind::Circle),
        "triangle" | "flowChartExtract" => p(ShapeKind::Triangle),
        "rtTriangle" => p(ShapeKind::RightTriangle),
        "rightArrow" => p(ShapeKind::Arrow),
        "leftArrow" => Plan { mirror: true, ..p(ShapeKind::Arrow) },
        "upArrow" => Plan { turn: 270.0, ..p(ShapeKind::Arrow) },
        "downArrow" => Plan { turn: 90.0, ..p(ShapeKind::Arrow) },
        "star5" => p(ShapeKind::Star),
        s if s.starts_with("star") => Plan { approximated: true, ..p(ShapeKind::Star) },
        s if s.ends_with("Arrow") => Plan { approximated: true, ..p(ShapeKind::Arrow) },
        _ => Plan { approximated: true, ..p(ShapeKind::Rectangle) },
    }
}

/// The corners of a straight-sided preset the course has no shape for, in a
/// `w` by `h` box. `adj` is the preset's first adjust value.
pub fn polygon(prst: &str, adj: Option<f64>, w: f64, h: f64) -> Option<Vec<(f64, f64)>> {
    let short = w.min(h);
    // PowerPoint measures these insets against the shorter side.
    let inset = |default: f64, max: f64| (adj.unwrap_or(default) / 100_000.0 * short).clamp(0.0, max);
    let (cx, cy) = (w / 2.0, h / 2.0);
    Some(match prst {
        "diamond" | "flowChartDecision" => vec![(cx, 0.0), (w, cy), (cx, h), (0.0, cy)],
        "pentagon" => vec![(cx, 0.0), (w, h * 0.382), (w * 0.809, h), (w * 0.191, h), (0.0, h * 0.382)],
        "homePlate" => {
            let d = inset(50_000.0, w);
            vec![(0.0, 0.0), (w - d, 0.0), (w, cy), (w - d, h), (0.0, h)]
        }
        "chevron" => {
            let d = inset(50_000.0, w);
            vec![(0.0, 0.0), (w - d, 0.0), (w, cy), (w - d, h), (0.0, h), (d, cy)]
        }
        "hexagon" => {
            let d = inset(25_000.0, cx);
            vec![(d, 0.0), (w - d, 0.0), (w, cy), (w - d, h), (d, h), (0.0, cy)]
        }
        "octagon" => {
            let d = inset(29_289.0, short / 2.0);
            vec![(d, 0.0), (w - d, 0.0), (w, d), (w, h - d), (w - d, h), (d, h), (0.0, h - d), (0.0, d)]
        }
        "parallelogram" | "flowChartInputOutput" => {
            let d = inset(25_000.0, w);
            vec![(d, 0.0), (w, 0.0), (w - d, h), (0.0, h)]
        }
        "trapezoid" => {
            let d = inset(25_000.0, cx);
            vec![(d, 0.0), (w - d, 0.0), (w, h), (0.0, h)]
        }
        "plus" => {
            let d = inset(25_000.0, short / 2.0);
            vec![(d, 0.0), (w - d, 0.0), (w - d, d), (w, d), (w, h - d), (w - d, h - d), (w - d, h), (d, h), (d, h - d), (0.0, h - d), (0.0, d), (d, d)]
        }
        _ => return None,
    })
}

/// Presets that are straight lines.
pub fn is_line(prst: &str) -> bool {
    prst == "line" || prst == "straightConnector1" || prst.starts_with("bentConnector") || prst.starts_with("curvedConnector")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xf(inner: &str) -> Xfrm {
        let doc_src = format!("<a:xfrm xmlns:a='x' {inner}</a:xfrm>");
        let doc = xml::parse(&doc_src).unwrap();
        Xfrm::read(doc.root_element()).unwrap()
    }

    #[test]
    fn reads_transforms() {
        let x = xf("rot='5400000' flipH='1'><a:off x='914400' y='-457200'/><a:ext cx='1828800' cy='0'/>");
        assert_eq!((x.x, x.y, x.cx, x.cy, x.rot, x.flip_h, x.flip_v), (914_400.0, -457_200.0, 1_828_800.0, 0.0, 90.0, true, false));
        assert_eq!(normalize_degrees(-90.0), 270.0);
        assert_eq!(normalize_degrees(720.0), 0.0);
    }

    #[test]
    fn emu_to_px_scaling() {
        // A 13.33in wide slide is 12192000 EMU: exactly the 1280px stage.
        let k = STAGE_WIDTH / 12_192_000.0;
        let s = Space::slide(k);
        assert_eq!(s.point(6_096_000.0, 3_429_000.0), (640.0, 360.0));
        // A 10in slide (9144000 EMU) is enlarged to the same stage width.
        let k = STAGE_WIDTH / 9_144_000.0;
        assert!((Space::slide(k).len(914_400.0, 0.0).0 - 128.0).abs() < 1e-9);
    }

    #[test]
    fn group_children_are_relative_to_the_group_or_flattened() {
        let g = xf("><a:off x='1000000' y='2000000'/><a:ext cx='2000000' cy='1000000'/><a:chOff x='100' y='200'/><a:chExt cx='1000' cy='500'/>");
        let top = Space::slide(1.0 / 10_000.0);
        // Child at its space's origin sits at the group's top-left corner.
        let nested = top.group(&g, true);
        assert_eq!(nested.point(100.0, 200.0), (0.0, 0.0));
        // The far corner of the child space is the group's far corner: 200 x 100 px.
        let far = nested.point(1100.0, 700.0);
        assert!((far.0 - 200.0).abs() < 1e-9 && (far.1 - 100.0).abs() < 1e-9, "{far:?}");
        let flat = top.group(&g, false);
        assert_eq!(flat.point(100.0, 200.0), (100.0, 200.0));
        // A group with an empty child space does not divide by zero.
        let z = xf("><a:off x='0' y='0'/><a:ext cx='10' cy='10'/><a:chOff x='0' y='0'/><a:chExt cx='0' cy='0'/>");
        assert!(top.group(&z, true).len(10.0, 10.0).0.is_finite());
    }

    #[test]
    fn presets() {
        assert_eq!(plan("rect", None, 10.0, 10.0).kind, ShapeKind::Rectangle);
        let r = plan("roundRect", Some(50_000.0), 200.0, 100.0);
        assert_eq!(r.radius, 50.0);
        assert_eq!(plan("roundRect", None, 100.0, 100.0).radius.round(), 17.0);
        assert_eq!(plan("ellipse", None, 1.0, 1.0).kind, ShapeKind::Circle);
        let up = plan("upArrow", None, 1.0, 1.0);
        assert_eq!((up.kind, up.turn), (ShapeKind::Arrow, 270.0));
        assert!(plan("leftArrow", None, 1.0, 1.0).mirror);
        assert!(plan("hexagon", None, 1.0, 1.0).approximated);
        assert!(!plan("star5", None, 1.0, 1.0).approximated);
        assert!(plan("star8", None, 1.0, 1.0).approximated);
        assert!(is_line("straightConnector1") && is_line("line") && !is_line("rect"));
    }
}
