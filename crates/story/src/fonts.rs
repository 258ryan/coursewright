//! The fonts a course names that SCORMCraft ships, given to the course as
//! its own font files: a `.story` names its fonts but doesn't carry them.

use serde_json::{Map, Value};

use crate::ctx::Notes;
use crate::media::AssetSink;

/// Font registry entries for the families `course` uses; their files go to `sink`.
pub fn attach(course: &Value, sink: &mut AssetSink, notes: &mut Notes) -> Map<String, Value> {
    let got = scormcraft_fonts::attach(course, true, |file, bytes| sink.intern_bytes(&format!("scormcraft-fonts/{file}"), file, bytes));
    for note in got.notes {
        notes.add(note);
    }
    got.fonts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_families_get_their_files_once() {
        let course = json!({ "scenes": [{ "blocks": [
            { "style": { "fontFamily": "Montserrat" } },
            { "style": { "fontFamily": "Montserrat Medium" } },
            { "style": { "fontFamily": "Comic Sans MS" } },
            { "content": { "en": "<p><span style=\"font-family:Open Sans;font-size:20px\">x</span></p>" } },
        ] }] });
        let mut sink = AssetSink::default();
        let mut notes = Notes::default();
        let fonts = attach(&course, &mut sink, &mut notes);
        assert!(notes.finish().iter().any(|n| n.contains("no open replacement") && n.contains("Comic Sans MS")));
        let mut keys: Vec<&str> = fonts.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["montserrat-100-900", "montserrat-100-900-italic", "montserrat-medium-500", "montserrat-medium-500-italic", "open-sans-300-800", "open-sans-300-800-italic"]);
        assert_eq!(fonts["montserrat-medium-500"]["family"], "Montserrat Medium");
        assert_eq!(fonts["montserrat-medium-500"]["url"], fonts["montserrat-100-900"]["url"], "one file serves both names");
        let assets = sink.into_assets();
        assert_eq!(assets.len(), 4);
        assert!(assets.iter().all(|a| a.mime_type == "font/woff2"));
        // The entries are valid registry entries.
        let reg: scormcraft_core::schema::FontRegistry = serde_json::from_value(Value::Object(fonts)).unwrap();
        assert_eq!(reg.len(), 6);
    }
}
