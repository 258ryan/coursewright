//! Gives a course the font files it names, for importers: a deck or a
//! `.story` names its fonts, and the course must carry them.

use std::collections::BTreeSet;

use scormcraft_core::types::Id;
use serde_json::{json, Map, Value};

/// What [`attach`] found: entries for `Course::fonts`, and what to tell the
/// author.
pub struct Attached {
    pub fonts: Map<String, Value>,
    pub notes: Vec<String>,
}

/// Font registry entries for the families `course` uses (and its theme's),
/// keyed as `Course::fonts` keys them; their files go to `sink`. A font that
/// isn't shipped is served by the open font closest to it, under its own
/// name, so the course keeps naming the font the author chose; `notes` say
/// which stand in and which have nothing.
/// `store` takes a font file's name and bytes and answers with the URL the
/// course is to use for it.
/// `stand_ins` also serves a font that isn't shipped with the closest open one.
pub fn attach(course: &Value, stand_ins: bool, mut store: impl FnMut(&str, &'static [u8]) -> String) -> Attached {
    let mut names = BTreeSet::new();
    families(course, &mut names);
    for k in ["heading", "body"] {
        if let Some(f) = course["theme"]["fonts"][k].as_str() {
            names.insert(f.to_owned());
        }
    }
    let mut out = Map::new();
    let mut stood_in: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for name in names {
        let found = match crate::find(&name) {
            Some(f) => f,
            None => match crate::substitute(&name).filter(|_| stand_ins) {
                Some((f, family)) => {
                    stood_in.push(format!("{name} with {family}"));
                    f
                }
                None => {
                    if stand_ins && !is_generic(&name) {
                        missing.push(name);
                    }
                    continue;
                }
            },
        };
        for face in found.faces {
            let weights: Vec<String> = match found.weight {
                Some(w) => vec![w.to_string()],
                None if face.weights.0 == face.weights.1 => vec![face.weights.0.to_string()],
                None => vec![face.weights.0.to_string(), face.weights.1.to_string()],
            };
            let url = store(face.file, face.bytes);
            let key: String = format!("{}-{}{}", name, weights.join("-"), if face.italic { "-italic" } else { "" })
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
                .take(80)
                .collect();
            out.insert(
                key,
                json!({
                    "id": Id::new(),
                    "family": name,
                    "source": "uploaded",
                    "weights": weights,
                    "italic": face.italic,
                    "url": url,
                    "fallback": if face.serif { "serif" } else { "sans-serif" },
                }),
            );
        }
    }
    let mut notes = Vec::new();
    if !stood_in.is_empty() {
        notes.push(format!("Fonts SCORMCraft doesn't ship were replaced by the open font closest to them: {}.", stood_in.join(", ")));
    }
    if !missing.is_empty() {
        notes.push(format!("Fonts with no open replacement show in the viewer's own font unless it has them: {}.", missing.join(", ")));
    }
    Attached { fonts: out, notes }
}

/// A generic family or a theme font reference, which needs no file.
fn is_generic(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui") || name.starts_with("var(")
}

/// Every `fontFamily` the course sets, and every `font-family` inside its text.
fn families(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    ("fontFamily", Value::String(f)) => {
                        out.insert(f.trim().to_owned());
                    }
                    _ => families(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| families(x, out)),
        Value::String(s) => {
            for part in s.split("font-family:").skip(1) {
                let f = part.split([';', '"', '\'', '>']).find(|f| !f.trim().is_empty()).unwrap_or_default();
                let f = f.replace("&quot;", "");
                let f = f.split(',').next().unwrap_or_default().trim();
                if !f.is_empty() {
                    out.insert(f.to_owned());
                }
            }
        }
        _ => {}
    }
}

