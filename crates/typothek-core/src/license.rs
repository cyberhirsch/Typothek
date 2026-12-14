//! License detection. A heuristic, not legal advice: every verdict says where
//! it came from and how sure it is, and the user can overrule it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::parse::FileMeta;

/// Key and display name of every license class. The index in this table is
/// the class number used in the snapshot.
pub const CLASSES: [(&str, &str); 8] = [
    ("unknown", "Unknown"),
    ("ofl", "SIL Open Font License"),
    ("apache", "Apache License"),
    ("ufl", "Ubuntu Font License"),
    ("public-domain", "Public domain / CC0"),
    ("personal", "Free for personal use"),
    ("commercial", "Commercial"),
    ("bundled", "Bundled with software"),
];

pub fn class_index(key: &str) -> u8 {
    CLASSES.iter().position(|(k, _)| *k == key).unwrap_or(0) as u8
}

/// Open licenses that allow commercial use and passing the font on.
pub fn is_open(class: u8) -> bool {
    (1..=4).contains(&class)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub class: &'static str,
    /// Where the verdict came from, in words the user can read.
    pub origin: String,
    /// 0.0 to 1.0.
    pub confidence: f32,
}

impl Default for Verdict {
    fn default() -> Self {
        Verdict { class: "unknown", origin: String::new(), confidence: 0.0 }
    }
}

/// Recognizes a license by wording or address.
pub fn classify_text(text: &str) -> Option<&'static str> {
    let t = text.to_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|n| t.contains(n));
    if any(&["scripts.sil.org/ofl", "sil open font license", "openfontlicense.org", "open font license"]) {
        Some("ofl")
    } else if any(&["apache.org/licenses", "apache license"]) {
        Some("apache")
    } else if any(&["ubuntu font licence", "ubuntu.com/legal/font-licence", "ubuntu font license"]) {
        Some("ufl")
    } else if any(&["public domain", "creativecommons.org/publicdomain", "cc0", "unlicense.org"]) {
        Some("public-domain")
    } else if any(&["personal use", "non-commercial", "noncommercial", "not for commercial"]) {
        Some("personal")
    } else {
        None
    }
}

/// License files found next to fonts, per folder.
#[derive(Default)]
pub struct SidecarCache(Mutex<HashMap<PathBuf, Option<(&'static str, String)>>>);

impl SidecarCache {
    fn lookup(&self, dir: &Path) -> Option<(&'static str, String)> {
        if let Some(hit) = self.0.lock().unwrap().get(dir) {
            return hit.clone();
        }
        let found = read_sidecars(dir);
        self.0.lock().unwrap().insert(dir.to_path_buf(), found.clone());
        found
    }
}

fn read_sidecars(dir: &Path) -> Option<(&'static str, String)> {
    let mut eula = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let stem = name.split('.').next().unwrap_or("");
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        let texty = matches!(ext, "txt" | "md" | "" | "html" | "rtf") || !name.contains('.');
        let license_like = ["ofl", "ufl", "license", "licence", "copying", "readme", "eula", "fontlog"]
            .iter()
            .any(|k| stem.starts_with(k));
        if !license_like {
            continue;
        }
        if texty {
            // The first part of the file names the license.
            use std::io::Read;
            let mut buf = vec![0u8; 8192];
            let n = std::fs::File::open(entry.path()).and_then(|mut f| f.read(&mut buf)).unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..n]);
            if let Some(class) = classify_text(&text) {
                return Some((class, format!("file {} in the font's folder", entry.file_name().to_string_lossy())));
            }
        }
        if stem.starts_with("eula") || (ext == "pdf" && (name.contains("license") || name.contains("eula"))) {
            eula = Some(("commercial", format!("file {} in the font's folder", entry.file_name().to_string_lossy())));
        }
    }
    eula
}

const COMMERCIAL_VENDORS: [&str; 12] = [
    "ADBE", "LINO", "MONO", "ITC", "BITS", "LTYP", "HOUS", "FBI", "URW", "DTF", "TF", "PARA",
];

pub fn classify(meta: &FileMeta, path: &Path, source_kind: &str, sidecars: &SidecarCache) -> Verdict {
    let Some(face) = meta.faces.first() else { return Verdict::default() };
    let verdict = |class, origin: &str, confidence| Verdict { class, origin: origin.to_string(), confidence };

    // 1. What the font says about itself.
    if let Some(class) = classify_text(&face.license_url) {
        return verdict(class, "license address in the font", 0.95);
    }
    if let Some(class) = classify_text(&face.license_text) {
        return verdict(class, "license text in the font", 0.9);
    }
    if let Some(class) = classify_text(&face.copyright) {
        return verdict(class, "copyright notice in the font", 0.7);
    }

    // 2. A license file beside the font, or one folder up (a "static"
    //    subfolder under the family folder is common).
    if let Some(dir) = path.parent() {
        for (d, conf) in [(Some(dir), 0.85), (dir.parent(), 0.7)] {
            if let Some((class, origin)) = d.and_then(|d| sidecars.lookup(d)) {
                return Verdict { class, origin, confidence: conf };
            }
        }
    }

    // 3. Fonts that ship with software.
    let maker = format!("{} {}", face.manufacturer, face.copyright).to_lowercase();
    let vendor = face.vendor.trim();
    if source_kind == "system" {
        return verdict("bundled", "it is in the Windows font folder", 0.8);
    }
    if vendor == "MS" || maker.contains("microsoft") {
        return verdict("bundled", "made by Microsoft", 0.7);
    }
    if maker.contains("apple inc") || maker.contains("apple computer") {
        return verdict("bundled", "made by Apple", 0.7);
    }

    // 4. Signs of a commercial license.
    let text = face.license_text.to_lowercase();
    if text.contains("license agreement") || text.contains("eula") || text.contains("may not be") {
        return verdict("commercial", "license text in the font", 0.6);
    }
    if COMMERCIAL_VENDORS.contains(&vendor) {
        return verdict("commercial", "the foundry sells its fonts", 0.5);
    }
    Verdict::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_texts() {
        assert_eq!(classify_text("https://scripts.sil.org/OFL"), Some("ofl"));
        assert_eq!(classify_text("Licensed under the Apache License, Version 2.0"), Some("apache"));
        assert_eq!(classify_text("Free for personal use only"), Some("personal"));
        assert_eq!(classify_text("All rights reserved."), None);
    }

    #[test]
    fn sidecar_file_decides() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("OFL.txt"), "SIL OPEN FONT LICENSE Version 1.1").unwrap();
        let cache = SidecarCache::default();
        let meta = FileMeta {
            format: crate::parse::Format::Ttf,
            faces: vec![Default::default()],
            skipped_faces: 0,
        };
        let v = classify(&meta, &dir.path().join("x.ttf"), "folder", &cache);
        assert_eq!(v.class, "ofl");
        assert!(v.origin.contains("OFL.txt"));
        let v = classify(&meta, &dir.path().join("static").join("x.ttf"), "folder", &cache);
        assert_eq!(v.class, "ofl", "one folder up counts");
    }
}
