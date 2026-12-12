//! Files taken from the deck that the course refers to.
//!
//! Assets are server records in SCORMCraft, so the importer cannot give a block
//! its final `src`. It writes a *placeholder* path instead (always a valid,
//! relative `MediaSrc`), returns the file bytes alongside, and the caller
//! uploads each file and then calls [`scormcraft_scorm::resolve`] with the real
//! locations. The types and the placeholder form are the SCORM importer's,
//! so the server swaps them with the code it already has.

use std::collections::HashMap;

use scormcraft_scorm::{mime_for, ImportAsset, PLACEHOLDER_PREFIX};

use crate::archive::Package;

/// Longest file name kept in a placeholder; the full name is in `name`.
const MAX_NAME_CHARS: usize = 80;

/// Collects the files a conversion refers to, each once.
#[derive(Debug, Default)]
pub struct AssetSink {
    assets: Vec<ImportAsset>,
    by_path: HashMap<String, usize>,
}

impl AssetSink {
    /// Register a file the importer brings itself (a font), once per `key`.
    pub fn intern_bytes(&mut self, key: &str, name: &str, bytes: &[u8]) -> String {
        if let Some(&i) = self.by_path.get(key) {
            return self.assets[i].placeholder.clone();
        }
        let n = self.assets.len() + 1;
        let placeholder = format!("{PLACEHOLDER_PREFIX}{n}/{}", sanitize(name));
        self.by_path.insert(key.to_owned(), self.assets.len());
        self.assets.push(ImportAsset { mime_type: mime_for(name).to_owned(), source_path: key.to_owned(), placeholder: placeholder.clone(), name: name.to_owned(), bytes: bytes.to_vec() });
        placeholder
    }

    /// Register the package file at `path`; its placeholder, or `None` if
    /// the deck has no such file.
    pub fn intern(&mut self, pkg: &Package, path: &str) -> Option<String> {
        let key = pkg.resolve_key(path)?.to_owned();
        if let Some(&i) = self.by_path.get(&key) {
            return Some(self.assets[i].placeholder.clone());
        }
        let bytes = pkg.get(&key)?.to_vec();
        let name = key.rsplit('/').next().unwrap_or(&key).to_owned();
        let short: String = name.chars().take(MAX_NAME_CHARS).collect();
        let n = self.assets.len() + 1;
        let placeholder = format!("{PLACEHOLDER_PREFIX}{n}/{}", sanitize(&short));
        let asset = ImportAsset { mime_type: mime_for(&name).to_owned(), source_path: key.clone(), placeholder: placeholder.clone(), name, bytes };
        self.by_path.insert(key, self.assets.len());
        self.assets.push(asset);
        Some(placeholder)
    }

    pub fn into_assets(self) -> Vec<ImportAsset> {
        self.assets
    }
}

/// Keep a file name safe inside a path: no separators, `..`, `%` or control
/// characters.
fn sanitize(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | '%' | ':') { '_' } else { c }).collect();
    cleaned.replace("..", "_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::testing::zip_of;

    #[test]
    fn interns_once_with_safe_placeholders() {
        let pkg = Package::read(&zip_of(&[("ppt/media/a b%2f.png", b"x"), ("c.js", b"y")])).unwrap();
        let mut sink = AssetSink::default();
        let p1 = sink.intern(&pkg, "ppt/media/a b%2f.png").unwrap();
        assert_eq!(sink.intern(&pkg, "PPT/MEDIA/A B%2F.PNG").as_deref(), Some(p1.as_str()));
        assert!(sink.intern(&pkg, "missing.png").is_none());
        assert!(scormcraft_core::MediaSrc::try_from(p1.as_str()).is_ok(), "{p1}");
        let a = sink.into_assets();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].mime_type, "image/png");
        assert_eq!(a[0].bytes, b"x");
        assert!(a[0].placeholder.starts_with(PLACEHOLDER_PREFIX));
    }
}
