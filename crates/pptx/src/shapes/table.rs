//! `a:tbl` becomes a group: a box for each cell's fill and outline, with a
//! text block over it, so column widths, merged cells and formatting
//! survive and the text stays editable.
//!
//! PowerPoint usually colours a table through a named table style rather
//! than on its cells. Those styles are built into PowerPoint, not stored in
//! the deck, so any styled table is drawn like the default one (Medium
//! Style 2) in the matching accent colour, and the import notes say so.

use scormcraft_core::schema::{Block, BlockKind, ShapeKind, VerticalAlign};
use scormcraft_core::Color;
use roxmltree::Node;

use super::{boxed, Part, Walker, MAX_BLOCKS, MAX_GROUP_NEST};
use crate::color::Rgba;
use crate::geom::{Space, Xfrm};
use crate::paint::{self, Line, Paint};
use crate::text::{BodyProps, LstStyle, RProps};
use crate::xml;

const NO_STYLE: &str = "{2D5ABB26-0587-4C30-8999-92F81FD0307C}";
const TABLE_GRID: &str = "{5940675A-B579-460E-94D1-54222C63F5DA}";
/// The "Medium Style 2" ids for accents 2 to 6; anything else uses accent 1.
const ACCENTS: [(&str, &str); 5] = [
    ("{21E4AEA4-8DFA-4A89-87EB-49C32662AFE8}", "accent2"),
    ("{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}", "accent3"),
    ("{00A15C55-8517-42AA-B614-E9B94910E393}", "accent4"),
    ("{7DF18680-E054-41AD-8BC1-D1AEF772440D}", "accent5"),
    ("{93296810-A885-4BE3-A3E7-6D5998B3A0CB}", "accent6"),
];
/// One point in EMU.
const PT: f64 = 12_700.0;

#[derive(Default)]
struct TableStyle {
    /// The accent a styled table is coloured with.
    accent: Option<&'static str>,
    grid: bool,
    first_row: bool,
    last_row: bool,
    first_col: bool,
    band_row: bool,
}

impl TableStyle {
    fn read(tbl: Node) -> TableStyle {
        let pr = xml::child(tbl, "tblPr");
        let flag = |name: &str| pr.and_then(|p| xml::flag(p, name)).unwrap_or(false);
        let id = pr.and_then(|p| xml::child(p, "tableStyleId")).map(xml::text_of).unwrap_or_default();
        let id = id.trim().to_ascii_uppercase();
        let accent = match id.as_str() {
            "" | NO_STYLE | TABLE_GRID => None,
            other => Some(ACCENTS.iter().find(|(i, _)| *i == other).map_or("accent1", |(_, a)| a)),
        };
        TableStyle { accent, grid: id == TABLE_GRID, first_row: flag("firstRow"), last_row: flag("lastRow"), first_col: flag("firstCol"), band_row: flag("bandRow") }
    }

    /// Header, total and first-column cells: strong fill, white bold text.
    fn strong(&self, row: usize, rows: usize, col: usize) -> bool {
        (self.first_row && row == 0) || (self.last_row && row + 1 == rows) || (self.first_col && col == 0)
    }
}

/// A cell that is drawn: merged-away cells are left out.
struct Cell<'a, 'b> {
    tc: Node<'a, 'b>,
    row: usize,
    col: usize,
    /// EMU, in the table frame's coordinates.
    frame: Xfrm,
}

fn spans(tc: Node, name: &str) -> usize {
    xml::num(tc, name).map_or(1, |v| (v as usize).clamp(1, 1_000))
}

fn layout<'a, 'b>(tbl: Node<'a, 'b>, xf: &Xfrm) -> Vec<Cell<'a, 'b>> {
    let widths: Vec<f64> = xml::child(tbl, "tblGrid").into_iter().flat_map(|g| xml::children(g, "gridCol")).map(|c| xml::num(c, "w").unwrap_or(0.0).max(0.0)).collect();
    let rows: Vec<Node> = xml::children(tbl, "tr").collect();
    let heights: Vec<f64> = rows.iter().map(|r| xml::num(*r, "h").unwrap_or(0.0).max(0.0)).collect();
    let mut cells = Vec::new();
    let mut y = xf.y;
    for (row, tr) in rows.iter().enumerate() {
        let mut x = xf.x;
        // Every grid position has its own `a:tc`, merged ones included.
        for (col, tc) in xml::children(*tr, "tc").enumerate().take(widths.len()) {
            let merged = xml::flag(tc, "hMerge") == Some(true) || xml::flag(tc, "vMerge") == Some(true);
            if !merged {
                let cx = widths.iter().skip(col).take(spans(tc, "gridSpan")).sum();
                let cy = heights.iter().skip(row).take(spans(tc, "rowSpan")).sum();
                let frame = Xfrm { x, y, cx, cy, rot: 0.0, flip_h: false, flip_v: false, ..*xf };
                cells.push(Cell { tc, row, col, frame });
            }
            x += widths[col];
        }
        y += heights[row];
    }
    cells
}

impl Walker<'_, '_> {
    /// Draw a table. False when it cannot be drawn cell by cell (no column
    /// grid, or too many cells), so the caller can fall back to plain text.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn table(&mut self, tbl: Node, xf: &Xfrm, cnv: Option<Node>, part: &Part, space: &Space, depth: usize, out: &mut Vec<Block>) -> bool {
        let cells = layout(tbl, xf);
        // At most a box and a text block for each cell, and the group.
        if cells.is_empty() || self.count + cells.len() * 2 + 1 > MAX_BLOCKS {
            return false;
        }
        let style = TableStyle::read(tbl);
        let rows = xml::children(tbl, "tr").count();
        if style.accent.is_some() {
            self.note("a table's style colours were approximated.");
        }
        let nested = depth < MAX_GROUP_NEST;
        let (x, y) = space.point(xf.x, xf.y);
        // Children of a group are placed relative to it.
        let origin = if nested { (x, y) } else { (0.0, 0.0) };
        let mut children = Vec::new();
        for cell in &cells {
            self.cell_box(cell, &style, rows, part, space, origin, &mut children);
            self.cell_text(cell, &style, rows, part, space, origin, &mut children);
        }
        if children.is_empty() {
            return true;
        }
        if nested {
            let (w, h) = cells.iter().fold((0.0_f64, 0.0_f64), |(w, h), c| (w.max(c.frame.x + c.frame.cx - xf.x), h.max(c.frame.y + c.frame.cy - xf.y)));
            let (w, h) = space.len(w, h);
            let (pos, size) = boxed(x, y, w, h, 0.0);
            let block = self.finish(Block::new(pos, size, BlockKind::Group { children }), cnv, 0.0, part);
            out.push(block);
        } else {
            out.append(&mut children);
        }
        true
    }

    fn scheme(&self, name: &str, tint: u32) -> Option<Rgba> {
        let src = format!("<a:solidFill xmlns:a='a'><a:schemeClr val='{name}'><a:tint val='{tint}'/></a:schemeClr></a:solidFill>");
        let doc = xml::parse(&src).ok()?;
        self.pal.color_in(doc.root_element(), None)
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_box(&mut self, cell: &Cell, style: &TableStyle, rows: usize, part: &Part, space: &Space, origin: (f64, f64), out: &mut Vec<Block>) {
        let tcpr = xml::child(cell.tc, "tcPr");
        let own = tcpr.and_then(|p| paint::read_fill(p, self.pal, None));
        let fill = own.or_else(|| {
            let accent = style.accent?;
            // Banding starts on the first row under the header.
            let banded = style.band_row && (cell.row + usize::from(!style.first_row)) % 2 == 1;
            let tint = if style.strong(cell.row, rows, cell.col) { 100_000 } else if banded { 40_000 } else { 20_000 };
            self.scheme(accent, tint).map(Paint::Solid)
        });
        let color = fill.as_ref().and_then(paint::flat_color).and_then(|c| Color::try_from(c.css()).ok());

        // A block has one outline for all four sides: the first side that sets one.
        let sides: Vec<Line> = ["lnL", "lnT", "lnR", "lnB"].iter().filter_map(|n| tcpr.and_then(|p| xml::child(p, n))).map(|ln| paint::read_line(ln, self.pal, None)).collect();
        let k = space.len(1.0, 0.0).0;
        let explicit = sides.iter().find_map(|l| paint::border(l, k, 0.0));
        let border = explicit.or_else(|| {
            if !sides.is_empty() {
                return None;
            }
            let color = if style.grid { self.pal.text_color() } else if style.accent.is_some() { Rgba::from_hex("FFFFFF")? } else { return None };
            let line = Line { paint: Some(Paint::Solid(color)), width: Some(PT), ..Default::default() };
            paint::border(&line, k, 0.0)
        });
        if color.is_none() && border.is_none() {
            return;
        }
        let (x, y) = space.point(cell.frame.x, cell.frame.y);
        let (w, h) = space.len(cell.frame.cx, cell.frame.cy);
        let (pos, size) = boxed(x - origin.0, y - origin.1, w, h, 0.0);
        let mut block = Block::new(pos, size, BlockKind::Shape { shape: ShapeKind::Rectangle, icon_id: None, color: color.clone() });
        block.base.fill = Some(color.unwrap_or_else(|| Color::hex("transparent")));
        block.base.border = border;
        let block = self.finish(block, None, 0.0, part);
        out.push(block);
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_text(&mut self, cell: &Cell, style: &TableStyle, rows: usize, part: &Part, space: &Space, origin: (f64, f64), out: &mut Vec<Block>) {
        let Some(txbody) = xml::child(cell.tc, "txBody") else { return };
        let mut stack = vec![self.styles.default.clone(), self.styles.other.clone()];
        if style.accent.is_some() && style.strong(cell.row, rows, cell.col) {
            stack.push(LstStyle::of_run(RProps { color: Rgba::from_hex("FFFFFF"), bold: Some(true), ..RProps::default() }));
        }
        // A cell's margins and alignment are on `a:tcPr`, not a `bodyPr`.
        let mut body = BodyProps::merge(&[]);
        if let Some(pr) = xml::child(cell.tc, "tcPr") {
            for (i, name) in ["marL", "marT", "marR", "marB"].iter().enumerate() {
                if let Some(v) = xml::num(pr, name) {
                    body.insets[i] = v.max(0.0);
                }
            }
            body.anchor = match xml::attr(pr, "anchor") {
                Some("ctr") => VerticalAlign::Center,
                Some("b") => VerticalAlign::Bottom,
                _ => VerticalAlign::Top,
            };
        }
        let Some(t) = self.convert_text(txbody, &stack, &body, part.rels) else { return };
        let jump = t.jump.clone();
        let (pos, size) = super::text_box(&cell.frame, space, &body);
        let pos = scormcraft_core::schema::Position { x: pos.x - origin.0, y: pos.y - origin.1 };
        for (i, block) in self.text_blocks(t, pos, size, 0.0).into_iter().enumerate() {
            let block = self.finish(block, None, 0.0, part);
            if let (0, Some(j)) = (i, jump.clone()) {
                self.links.push((block.base.id.clone(), j));
            }
            out.push(block);
        }
    }
}
