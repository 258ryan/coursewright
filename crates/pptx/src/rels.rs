//! Part relationships (`_rels/*.rels`) and the hyperlinks that use them.

use std::collections::HashMap;

use roxmltree::Node;

use crate::archive::{self, Package};
use crate::xml;

#[derive(Debug, Clone)]
pub struct Rel {
    /// The last segment of the relationship type (`image`, `slide`, ...).
    pub kind: String,
    pub target: String,
    pub external: bool,
}

/// The relationships of one part.
#[derive(Debug, Clone, Default)]
pub struct Rels {
    /// Package path of the part these belong to.
    pub part: String,
    by_id: HashMap<String, Rel>,
}

impl Rels {
    pub fn load(pkg: &Package, part: &str) -> Rels {
        let mut rels = Rels { part: part.to_owned(), by_id: HashMap::new() };
        let Some(bytes) = pkg.get(&archive::rels_path(part)) else { return rels };
        let text = xml::decode(bytes);
        let Ok(doc) = xml::parse(&text) else { return rels };
        for r in xml::descendants(doc.root_element(), "Relationship") {
            let (Some(id), Some(ty), Some(target)) = (xml::attr(r, "Id"), xml::attr(r, "Type"), xml::attr(r, "Target")) else { continue };
            let kind = ty.rsplit('/').next().unwrap_or(ty).to_owned();
            let external = xml::attr(r, "TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
            rels.by_id.insert(id.to_owned(), Rel { kind, target: target.to_owned(), external });
        }
        rels
    }

    pub fn get(&self, id: &str) -> Option<&Rel> {
        self.by_id.get(id)
    }

    /// The package path an internal relationship points at.
    pub fn path(&self, id: &str) -> Option<String> {
        let r = self.get(id)?;
        if r.external {
            return None;
        }
        archive::resolve_target(&self.part, &r.target)
    }

    /// The first internal relationship of `kind`, as a package path.
    pub fn first_of(&self, kind: &str) -> Option<String> {
        let mut ids: Vec<&String> = self.by_id.iter().filter(|(_, r)| r.kind == kind && !r.external).map(|(id, _)| id).collect();
        ids.sort();
        archive::resolve_target(&self.part, &self.by_id[ids.first()?.as_str()].target)
    }
}

/// Where a hyperlink or click action leads.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Url(String),
    /// A slide, by its package path.
    Slide(String),
    Next,
    Prev,
    First,
    Last,
    /// "End show".
    End,
}

/// Read an `a:hlinkClick` / `a:hlinkHover` element.
pub fn link_of(n: Node, rels: &Rels) -> Option<Link> {
    let action = xml::attr(n, "action").unwrap_or("");
    if let Some(jump) = action.strip_prefix("ppaction://hlinkshowjump?jump=") {
        return match jump {
            "nextslide" => Some(Link::Next),
            "previousslide" => Some(Link::Prev),
            "firstslide" => Some(Link::First),
            "lastslide" => Some(Link::Last),
            "endshow" => Some(Link::End),
            _ => None,
        };
    }
    let rel = rels.get(xml::rattr(n, "id")?)?;
    if action.starts_with("ppaction://hlinksldjump") {
        return rels.path(xml::rattr(n, "id")?).map(Link::Slide);
    }
    if rel.external {
        return Some(Link::Url(rel.target.trim().to_owned()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::testing::zip_of;

    fn rels() -> Rels {
        let xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="rId1" Type="http://x/relationships/image" Target="../media/a.png"/>
          <Relationship Id="rId2" Type="http://x/relationships/hyperlink" Target="https://example.com/" TargetMode="External"/>
          <Relationship Id="rId3" Type="http://x/relationships/slide" Target="slide2.xml"/>
          <Relationship Id="rId4" Type="http://x/relationships/image" Target="../../../outside.png"/>
        </Relationships>"#;
        let pkg = Package::read(&zip_of(&[("ppt/slides/_rels/slide1.xml.rels", xml.as_bytes())])).unwrap();
        Rels::load(&pkg, "ppt/slides/slide1.xml")
    }

    #[test]
    fn resolves_internal_targets_only_inside_the_package() {
        let r = rels();
        assert_eq!(r.path("rId1").as_deref(), Some("ppt/media/a.png"));
        assert_eq!(r.path("rId2"), None, "external");
        assert_eq!(r.path("rId4"), None, "climbs out of the package");
        assert_eq!(r.path("missing"), None);
        assert_eq!(r.first_of("slide").as_deref(), Some("ppt/slides/slide2.xml"));
    }

    #[test]
    fn links() {
        let r = rels();
        let doc = xml::parse(
            "<a:x xmlns:a='a' xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships'>\
             <a:hlinkClick r:id='rId2'/><a:hlinkClick r:id='rId3' action='ppaction://hlinksldjump'/>\
             <a:hlinkClick r:id='' action='ppaction://hlinkshowjump?jump=nextslide'/>\
             <a:hlinkClick r:id='' action='ppaction://hlinkshowjump?jump=endshow'/></a:x>",
        )
        .unwrap();
        let got: Vec<_> = xml::descendants(doc.root_element(), "hlinkClick").map(|n| link_of(n, &r)).collect();
        assert_eq!(got[0], Some(Link::Url("https://example.com/".into())));
        assert_eq!(got[1], Some(Link::Slide("ppt/slides/slide2.xml".into())));
        assert_eq!(got[2], Some(Link::Next));
        assert_eq!(got[3], Some(Link::End));
    }
}
