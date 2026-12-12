//! PowerPoint's preset shapes (clouds, callouts, block arrows ...) as SVG, for
//! the importers. The outlines are copied from craft-libs: see NOTICE.

// Copied code is kept as it came.
#[allow(clippy::all, dead_code, unused_imports)]
mod preset;
#[allow(clippy::all, dead_code)]
mod preset_text;

use preset::{FillMode, adjust_defaults, build, info};

/// Whether `name` is a preset this crate can draw.
pub fn known(name: &str) -> bool {
    info(name).is_some()
}

/// The preset `name` drawn in a `w` by `h` box. `adjust` holds the file's
/// adjust values by their guide names (`adj`, `adj1`, `adj2` ...); those left
/// out take the preset's defaults. `fill` and `stroke` are CSS colours.
pub fn svg(name: &str, adjust: &[(&str, f64)], w: f64, h: f64, fill: Option<&str>, stroke: Option<(&str, f64)>) -> Option<String> {
    if !known(name) || !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let mut values = adjust_defaults(name).to_vec();
    for (guide, value) in adjust {
        let at = match guide.strip_prefix("adj") {
            Some("") => Some(0),
            Some(n) => n.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
            None => None,
        };
        if let Some(slot) = at.and_then(|i| values.get_mut(i)).filter(|_| value.is_finite()) {
            *slot = *value;
        }
    }
    let mut paths = String::new();
    for part in build(name, w, h, &values)?.paths {
        let d = part.path.to_svg();
        let face = fill.filter(|_| part.fill != FillMode::None).unwrap_or("none");
        let line = match stroke {
            Some((colour, width)) if part.stroke => format!("stroke=\"{colour}\" stroke-width=\"{width:.1}\""),
            _ => "stroke=\"none\"".to_owned(),
        };
        let rule = if part.even_odd { " fill-rule=\"evenodd\"" } else { "" };
        paths.push_str(&format!("<path d=\"{d}\" fill=\"{face}\" {line}{rule}/>"));
        // The shaded faces of cubes, ribbons and the like.
        let shade = match part.fill {
            FillMode::Lighten => Some(("#fff", 0.4)),
            FillMode::LightenLess => Some(("#fff", 0.2)),
            FillMode::Darken => Some(("#000", 0.4)),
            FillMode::DarkenLess => Some(("#000", 0.2)),
            FillMode::Norm | FillMode::None => None,
        };
        if let Some((tint, strength)) = shade.filter(|_| face != "none") {
            paths.push_str(&format!("<path d=\"{d}\" fill=\"{tint}\" fill-opacity=\"{strength}\" stroke=\"none\"{rule}/>"));
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.1} {h:.1}\" overflow=\"visible\">{paths}</svg>"
    ))
}

/// One path's data for the outline of preset `name`, with its default
/// adjustments: for an object whose fill and line are applied to it whole.
pub fn outline(name: &str, w: f64, h: f64) -> Option<String> {
    if !known(name) || !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let parts = build(name, w, h, adjust_defaults(name))?.paths;
    let filled = parts.iter().any(|p| p.fill != FillMode::None);
    Some(parts.iter().filter(|p| !filled || p.fill != FillMode::None).map(|p| p.path.to_svg()).collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_draws_without_failing() {
        for p in preset::CATALOG {
            for (w, h) in [(200.0, 100.0), (1.0, 400.0)] {
                let made = svg(p.name, &[("adj1", 1e12), ("adj2", -1e12)], w, h, Some("#123456"), None);
                let made = made.unwrap_or_else(|| panic!("{} drew nothing", p.name));
                assert!(!made.contains("NaN") && !made.contains("inf"), "{}: {made}", p.name);
            }
        }
    }

    #[test]
    fn an_adjust_value_changes_the_outline() {
        let at = |v: f64| svg("donut", &[("adj", v)], 100.0, 100.0, Some("red"), None).unwrap();
        assert_ne!(at(10_000.0), at(40_000.0));
        assert!(svg("not a shape", &[], 10.0, 10.0, None, None).is_none());
        assert!(svg("cloud", &[], f64::NAN, 10.0, None, None).is_none());
    }
}
