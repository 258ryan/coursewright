//! The fill and outline of a block, wherever it keeps them. Most blocks have
//! `fill` and `border`; the outlines an import draws as vectors (diamonds,
//! chevrons, lines) carry their colours inside the SVG.

use scormcraft_core::schema::{Block, BlockKind, ShapeKind};
use scormcraft_core::Color;

/// What "no colour" is written as.
const NONE: &str = "transparent";

fn vector(b: &Block) -> Option<&str> {
    let BlockKind::Svg { markup: Some(m), .. } = &b.kind else { return None };
    let drawn_by_import = m.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"") && (m.contains("<line ") || m.matches("<polygon ").count() == 1) && !m.contains("<path");
    drawn_by_import.then_some(m.as_str())
}

/// `attr`'s value in the first `<tag>`.
fn attr<'a>(markup: &'a str, tag: &str, attr: &str) -> Option<&'a str> {
    let at = markup.find(&format!("<{tag} "))?;
    let element = &markup[at..at + markup[at..].find('>')?];
    element.split(&format!(" {attr}=\"")).nth(1)?.split('"').next()
}

/// `markup` with `attr` of every `<tag>` set to `value`.
fn set_attr(markup: &str, tag: &str, attr: &str, value: &str) -> String {
    let open = format!("<{tag} ");
    let key = format!(" {attr}=\"");
    let mut parts = markup.split(&open);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(&open);
        let end = part.find('>').unwrap_or(part.len());
        match part[..end].find(&key).map(|i| i + key.len()).and_then(|from| part[from..end].find('"').map(|n| (from, from + n))) {
            Some((from, to)) => {
                out.push_str(&part[..from]);
                out.push_str(value);
                out.push_str(&part[to..]);
            }
            None => out.push_str(part),
        }
    }
    out
}

fn shown(value: &str) -> String {
    if value == "none" { NONE.to_owned() } else { value.to_owned() }
}

/// The colour the block is filled with, as written; empty when it has none.
pub fn fill(b: &Block) -> String {
    match vector(b) {
        Some(m) => shown(attr(m, "polygon", "fill").filter(|_| !m.contains("<line ")).unwrap_or("none")),
        None => b.base.fill.clone().or_else(|| b.kind.default_fill()).map(|c| c.to_string()).unwrap_or_default(),
    }
}

/// The outline's colour, empty when the block has no outline to colour.
pub fn line(b: &Block) -> String {
    match vector(b) {
        Some(m) => shown(attr(m, "line", "stroke").or_else(|| attr(m, "polygon", "stroke")).unwrap_or("none")),
        None => b.base.border.as_ref().map(|x| x.color.to_string()).unwrap_or_default(),
    }
}

/// Fill with `colour`, or with nothing. Either replaces an imported gradient
/// or picture fill, which would otherwise paint over it.
pub fn set_fill(b: &mut Block, colour: Option<Color>) {
    let drawn = vector(b).map(str::to_owned);
    match (drawn, &mut b.kind) {
        (Some(m), BlockKind::Svg { markup, .. }) => {
            // A line has no inside: its arrowheads follow the line's colour.
            if !m.contains("<line ") {
                *markup = Some(set_attr(&m, "polygon", "fill", colour.as_ref().map_or("none", Color::as_str)));
            }
        }
        _ => {
            b.base.fill = Some(colour.unwrap_or_else(|| Color::hex(NONE)));
            b.base.background = None;
        }
    }
}

/// Colour the outline, giving the block one if it had none; `None` removes it.
pub fn set_line(b: &mut Block, colour: Option<Color>) {
    let drawn = vector(b).map(str::to_owned);
    match (drawn, &mut b.kind) {
        (Some(m), BlockKind::Svg { markup, .. }) => {
            let value = colour.as_ref().map_or("none", Color::as_str);
            let new = if m.contains("<line ") {
                set_attr(&set_attr(&m, "line", "stroke", value), "polygon", "fill", value)
            } else {
                let width = attr(&m, "polygon", "stroke-width").and_then(|w| w.parse::<f64>().ok()).unwrap_or(0.0);
                let m = if colour.is_some() && width <= 0.0 { set_attr(&m, "polygon", "stroke-width", "2.0") } else { m };
                set_attr(&m, "polygon", "stroke", value)
            };
            *markup = Some(new);
        }
        _ => match colour {
            Some(c) => {
                let border = b.base.border.get_or_insert_with(Default::default);
                border.color = c;
                if border.width == 0.0 {
                    border.width = 2.0;
                }
            }
            // Keep the corners' rounding.
            None => {
                if let Some(border) = b.base.border.as_mut() {
                    border.width = 0.0;
                }
            }
        },
    }
}

/// Whether the block has a box whose corners can be rounded.
pub fn has_corners(b: &Block) -> bool {
    !matches!(&b.kind, BlockKind::Svg { .. } | BlockKind::Group { .. } | BlockKind::Shape { shape: ShapeKind::Circle | ShapeKind::Triangle | ShapeKind::RightTriangle | ShapeKind::Line | ShapeKind::Arrow | ShapeKind::Star, .. })
}

/// Round all four corners by `radius` pixels.
pub fn set_corners(b: &mut Block, radius: f64) {
    let border = b.base.border.get_or_insert_with(Default::default);
    border.radius = radius.clamp(0.0, 1000.0);
    // Corner-by-corner radii would win over this one.
    border.radii = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::schema::{Position, Size};

    fn block(kind: BlockKind) -> Block {
        Block::new(Position { x: 0.0, y: 0.0 }, Size { width: 10.0, height: 10.0 }, kind)
    }

    #[test]
    fn a_drawn_outline_takes_fill_and_line_in_its_svg() {
        let markup = "<svg xmlns=\"http://www.w3.org/2000/svg\"><polygon points=\"0,0 1,1\" fill=\"#ff0000\" stroke=\"none\" stroke-width=\"0.0\"/></svg>";
        let mut b = block(BlockKind::Svg { src: String::new(), markup: Some(markup.into()) });
        assert_eq!((fill(&b).as_str(), line(&b).as_str()), ("#ff0000", "transparent"));
        set_fill(&mut b, None);
        set_line(&mut b, Some(Color::hex("#00ff00")));
        assert_eq!((fill(&b).as_str(), line(&b).as_str()), ("transparent", "#00ff00"));
        assert!(vector(&b).unwrap().contains("stroke-width=\"2.0\""));
        set_fill(&mut b, Some(Color::hex("#0000ff80")));
        set_line(&mut b, None);
        assert_eq!((fill(&b).as_str(), line(&b).as_str()), ("#0000ff80", "transparent"));
    }

    #[test]
    fn no_outline_keeps_round_corners() {
        let mut b = block(BlockKind::Embed { html: String::new() });
        set_line(&mut b, Some(Color::hex("#000000")));
        b.base.border.as_mut().unwrap().radius = 8.0;
        set_line(&mut b, None);
        let border = b.base.border.unwrap();
        assert_eq!((border.width, border.radius), (0.0, 8.0));
    }
}
