//! State shared by every slide of one import.

use std::collections::HashMap;

use scormcraft_core::Id;

use crate::archive::Package;
use crate::assets::AssetSink;
use crate::chart::{self, Chart};
use crate::color::Palette;
use crate::geom::{EMU_PER_PX, STAGE_WIDTH};
use crate::notes::Notes;
use crate::xml;

pub struct Deck<'p> {
    pub pkg: &'p Package,
    /// Stage pixels per EMU.
    pub k: f64,
    /// Stage pixels per point of font size.
    pub px_per_pt: f64,
    pub assets: AssetSink,
    pub notes: Notes,
    pub locale: String,
    /// Slide part path to the slide's SCORMCraft id.
    pub slide_ids: HashMap<String, Id>,
    /// The slides' ids in deck order.
    pub slide_order: Vec<Id>,
    /// `ppt/presentation.xml`, for its default text style.
    pub presentation: String,
    /// Variables the slides' click animations count with.
    pub variables: Vec<scormcraft_core::schema::Variable>,
}

impl<'p> Deck<'p> {
    pub fn new(pkg: &'p Package, slide_width_emu: f64, locale: String, presentation: String) -> Deck<'p> {
        let k = STAGE_WIDTH / slide_width_emu;
        // 96 dpi: a point is 4/3 of a CSS pixel, before scaling to the stage.
        let px_per_pt = (96.0 / 72.0) * k * EMU_PER_PX;
        Deck { pkg, k, px_per_pt, assets: AssetSink::default(), notes: Notes::default(), locale, slide_ids: HashMap::new(), slide_order: Vec::new(), presentation, variables: Vec::new() }
    }

    /// Register a package file as an asset; its placeholder path.
    pub fn intern(&mut self, path: &str) -> Option<String> {
        self.assets.intern(self.pkg, path)
    }

    /// The first or last slide's id.
    pub fn edge_slide(&self, first: bool) -> Option<Id> {
        if first { self.slide_order.first() } else { self.slide_order.last() }.cloned()
    }

    /// A chart part's data, when it is a kind that can be drawn.
    pub fn chart(&self, path: &str, pal: &Palette) -> Option<Chart> {
        let text = xml::decode(self.pkg.get(path)?);
        let doc = xml::parse(&text).ok()?;
        chart::read(doc.root_element(), pal)
    }

    /// The title text of a chart part, if it has one.
    pub fn chart_title(&self, path: &str) -> Option<String> {
        let text = xml::decode(self.pkg.get(path)?);
        let doc = xml::parse(&text).ok()?;
        let title = xml::find(doc.root_element(), "title")?;
        let t: String = xml::descendants(title, "t").map(xml::text_of).collect();
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        (!t.is_empty()).then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widescreen_decks_are_one_to_one() {
        let pkg = Package::default();
        let d = Deck::new(&pkg, 12_192_000.0, "en".into(), String::new());
        assert!((d.k * 12_192_000.0 - 1280.0).abs() < 1e-9);
        // 18pt text is 24 CSS pixels at 1280 wide.
        assert!((d.px_per_pt * 18.0 - 24.0).abs() < 1e-9);
    }

    #[test]
    fn narrower_decks_are_enlarged_to_the_stage() {
        let pkg = Package::default();
        let d = Deck::new(&pkg, 9_144_000.0, "en".into(), String::new());
        assert!((d.px_per_pt * 18.0 - 24.0 * 1280.0 / 960.0).abs() < 1e-9);
    }
}
