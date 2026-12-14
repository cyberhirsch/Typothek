//! Reads the metadata Typothek indexes from one font file.
//!
//! Input is untrusted: every count read from a file is capped, and
//! [`parse_guarded`] turns a panic in a parser into an error for that file.

use std::collections::BTreeSet;

use skrifa::attribute::Style;
use skrifa::raw::types::Tag;
use skrifa::raw::{FileRef, FontRef, TableProvider};
use skrifa::string::StringId;
use skrifa::MetadataProvider;

/// Container format of a font file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Ttf,
    Otf,
    Ttc,
    Otc,
    Woff,
    Woff2,
}

impl Format {
    pub const ALL: [Format; 6] = [
        Format::Ttf,
        Format::Otf,
        Format::Ttc,
        Format::Otc,
        Format::Woff,
        Format::Woff2,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Format::Ttf => "ttf",
            Format::Otf => "otf",
            Format::Ttc => "ttc",
            Format::Otc => "otc",
            Format::Woff => "woff",
            Format::Woff2 => "woff2",
        }
    }

    pub fn from_name(s: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.as_str() == s)
    }
}

pub const COLOR_COLR: u8 = 1;
pub const COLOR_SVG: u8 = 2;
pub const COLOR_CBDT: u8 = 4;
pub const COLOR_SBIX: u8 = 8;

pub const SLANT_NORMAL: u8 = 0;
pub const SLANT_ITALIC: u8 = 1;
pub const SLANT_OBLIQUE: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub tag: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// Everything indexed for one face (one font inside a file).
#[derive(Debug, Clone, Default)]
pub struct FaceMeta {
    pub index: u32,
    /// Typographic family (name ID 16, then 1). Empty if the font has none.
    pub family: String,
    /// Typographic style (name ID 17, then 2).
    pub style: String,
    pub full_name: String,
    pub postscript_name: String,
    /// 1–1000, as in OS/2 `usWeightClass`.
    pub weight: u16,
    /// Width in percent of normal (100 = normal).
    pub width: f32,
    pub slant: u8,
    pub monospace: bool,
    pub panose: [u8; 10],
    /// OS/2 `sFamilyClass` (IBM class in the high byte).
    pub family_class: i16,
    /// OS/2 `fsType` embedding permissions.
    pub fs_type: u16,
    /// OS/2 `achVendID`.
    pub vendor: String,
    pub units_per_em: u16,
    pub x_height: i16,
    pub cap_height: i16,
    pub glyph_count: u32,
    /// Bit set of `COLOR_*`.
    pub color_flags: u8,
    pub axes: Vec<Axis>,
    pub instance_count: u32,
    /// OpenType feature tags from GSUB and GPOS, sorted, no duplicates.
    pub features: Vec<String>,
    /// Supported code points as sorted inclusive ranges.
    pub coverage: Vec<(u32, u32)>,
    pub codepoint_count: u32,
    pub designer: String,
    pub manufacturer: String,
    pub version: String,
    pub copyright: String,
    pub license_text: String,
    pub license_url: String,
    /// Bit mask over `facets::SCRIPTS`.
    pub scripts: u64,
    /// Bit mask over `facets::LANGUAGES`.
    pub langs: u64,
    /// Appearance class, one of `facets::CLASS_*`.
    pub class: u8,
    /// Named instances of a variable font: name and one value per axis.
    pub instances: Vec<(String, Vec<f32>)>,
}

impl FaceMeta {
    pub fn is_variable(&self) -> bool {
        !self.axes.is_empty()
    }

    /// Coverage as bytes: little-endian `u32` pairs (first, last).
    pub fn coverage_blob(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.coverage.len() * 8);
        for (a, b) in &self.coverage {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
        }
        out
    }

    /// Named instances as text: `Bold=700,100|Light=300,100`.
    pub fn instances_text(&self) -> String {
        self.instances
            .iter()
            .map(|(name, coords)| {
                let name: String = name.chars().filter(|c| *c != '|' && *c != '=').collect();
                let coords: Vec<String> = coords.iter().map(|c| c.to_string()).collect();
                format!("{}={}", name, coords.join(","))
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    /// Axes as text: `wght:100:400:900;wdth:75:100:125`.
    pub fn axes_text(&self) -> String {
        self.axes
            .iter()
            .map(|a| format!("{}:{}:{}:{}", a.tag, a.min, a.default, a.max))
            .collect::<Vec<_>>()
            .join(";")
    }
}

pub fn coverage_from_blob(blob: &[u8]) -> Vec<(u32, u32)> {
    blob.chunks_exact(8)
        .map(|c| {
            (
                u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
            )
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct FileMeta {
    pub format: Format,
    pub faces: Vec<FaceMeta>,
    /// Faces of a collection that could not be read.
    pub skipped_faces: u32,
}

/// Largest decompressed WOFF accepted.
const MAX_WOFF_SFNT: usize = 128 * 1024 * 1024;
/// A WOFF may not claim to expand by more than this factor.
const MAX_WOFF_RATIO: usize = 100;
const MAX_COLLECTION_FACES: u32 = 1024;
const MAX_FEATURES: usize = 2048;
const MAX_MAPPINGS: usize = 4_000_000;
const MAX_AXES: usize = 64;
const MAX_INSTANCES: usize = 256;
const MAX_NAME_CHARS: usize = 256;
const MAX_TEXT_CHARS: usize = 16_384;

/// Parses a font file and turns a panic inside a parser into an error.
pub fn parse_guarded(data: &[u8]) -> Result<FileMeta, String> {
    match std::panic::catch_unwind(|| parse_bytes(data)) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            Err(format!("parser panicked: {msg}"))
        }
    }
}

pub fn parse_bytes(data: &[u8]) -> Result<FileMeta, String> {
    if data.len() < 12 {
        return Err("file is too short to be a font".into());
    }
    match &data[..4] {
        b"wOFF" => {
            check_woff_size(data)?;
            let sfnt = wuff::decompress_woff1(data).map_err(|e| format!("WOFF: {e:?}"))?;
            parse_sfnt(&sfnt, Some(Format::Woff))
        }
        b"wOF2" => {
            check_woff_size(data)?;
            let sfnt = wuff::decompress_woff2(data).map_err(|e| format!("WOFF2: {e:?}"))?;
            parse_sfnt(&sfnt, Some(Format::Woff2))
        }
        _ => parse_sfnt(data, None),
    }
}

/// WOFF and WOFF2 both store `totalSfntSize` at byte 16.
fn check_woff_size(data: &[u8]) -> Result<(), String> {
    if data.len() < 20 {
        return Err("WOFF header is cut off".into());
    }
    let total = u32::from_be_bytes([data[16], data[17], data[18], data[19]]) as usize;
    if total > MAX_WOFF_SFNT || total > data.len().saturating_mul(MAX_WOFF_RATIO) {
        return Err(format!("WOFF claims an implausible size of {total} bytes"));
    }
    Ok(())
}

fn parse_sfnt(data: &[u8], container: Option<Format>) -> Result<FileMeta, String> {
    let file = FileRef::new(data).map_err(|e| format!("not a readable font: {e}"))?;
    let mut faces = Vec::new();
    let mut skipped = 0u32;
    let mut cff = false;
    let is_collection = match file {
        FileRef::Font(font) => {
            cff = has_cff(&font);
            faces.push(parse_face(&font, 0)?);
            false
        }
        FileRef::Collection(c) => {
            let n = c.len();
            if n == 0 {
                return Err("font collection is empty".into());
            }
            if n > MAX_COLLECTION_FACES {
                return Err(format!("font collection claims {n} faces"));
            }
            let mut last_error = String::new();
            for i in 0..n {
                match c.get(i).map_err(|e| e.to_string()).and_then(|font| {
                    if i == 0 {
                        cff = has_cff(&font);
                    }
                    parse_face(&font, i)
                }) {
                    Ok(face) => faces.push(face),
                    Err(e) => {
                        skipped += 1;
                        last_error = e;
                    }
                }
            }
            if faces.is_empty() {
                return Err(format!("no readable face in collection: {last_error}"));
            }
            true
        }
    };
    let format = container.unwrap_or(match (is_collection, cff) {
        (false, false) => Format::Ttf,
        (false, true) => Format::Otf,
        (true, false) => Format::Ttc,
        (true, true) => Format::Otc,
    });
    Ok(FileMeta {
        format,
        faces,
        skipped_faces: skipped,
    })
}

fn has_table(font: &FontRef, tag: &[u8; 4]) -> bool {
    font.table_data(Tag::new(tag)).is_some()
}

fn has_cff(font: &FontRef) -> bool {
    has_table(font, b"CFF ") || has_table(font, b"CFF2")
}

fn clean(s: impl Iterator<Item = char>, max: usize) -> String {
    let s: String = s
        .filter(|c| !c.is_control() || *c == '\n')
        .take(max)
        .collect();
    s.trim().to_string()
}

fn name(font: &FontRef, id: StringId, max: usize) -> String {
    font.localized_strings(id)
        .english_or_first()
        .map(|s| clean(s.chars(), max))
        .unwrap_or_default()
}

fn first_name(font: &FontRef, ids: &[StringId]) -> String {
    ids.iter()
        .map(|id| name(font, *id, MAX_NAME_CHARS))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn parse_face(font: &FontRef, index: u32) -> Result<FaceMeta, String> {
    // A face without a head table is not a usable font.
    let head = font.head().map_err(|e| format!("head table: {e}"))?;

    let mut m = FaceMeta {
        index,
        units_per_em: head.units_per_em(),
        ..Default::default()
    };

    m.family = first_name(
        font,
        &[StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME],
    );
    m.style = first_name(
        font,
        &[StringId::TYPOGRAPHIC_SUBFAMILY_NAME, StringId::SUBFAMILY_NAME],
    );
    m.full_name = name(font, StringId::FULL_NAME, MAX_NAME_CHARS);
    m.postscript_name = name(font, StringId::POSTSCRIPT_NAME, MAX_NAME_CHARS);
    m.designer = name(font, StringId::DESIGNER, MAX_NAME_CHARS);
    m.manufacturer = name(font, StringId::MANUFACTURER, MAX_NAME_CHARS);
    m.version = name(font, StringId::VERSION_STRING, MAX_NAME_CHARS);
    m.copyright = name(font, StringId::COPYRIGHT_NOTICE, MAX_TEXT_CHARS);
    m.license_text = name(font, StringId::LICENSE_DESCRIPTION, MAX_TEXT_CHARS);
    m.license_url = name(font, StringId::LICENSE_URL, MAX_NAME_CHARS);

    let attrs = font.attributes();
    m.weight = attrs.weight.value().clamp(1.0, 1000.0) as u16;
    m.width = attrs.stretch.percentage();
    m.slant = match attrs.style {
        Style::Normal => SLANT_NORMAL,
        Style::Italic => SLANT_ITALIC,
        Style::Oblique(_) => SLANT_OBLIQUE,
    };

    if let Ok(os2) = font.os2() {
        let p = os2.panose_10();
        if p.len() == 10 {
            m.panose.copy_from_slice(p);
        }
        m.family_class = os2.s_family_class();
        m.fs_type = os2.fs_type();
        m.vendor = clean(os2.ach_vend_id().to_string().chars(), 4);
        m.x_height = os2.sx_height().unwrap_or(0);
        m.cap_height = os2.s_cap_height().unwrap_or(0);
    }

    let fixed_pitch = font.post().map(|p| p.is_fixed_pitch() != 0).unwrap_or(false);
    // PANOSE: family kind 2 (Latin text) with proportion 9 means monospaced.
    m.monospace = fixed_pitch || (m.panose[0] == 2 && m.panose[3] == 9);

    m.glyph_count = font.maxp().map(|t| t.num_glyphs() as u32).unwrap_or(0);

    for (tag, flag) in [
        (b"COLR", COLOR_COLR),
        (b"SVG ", COLOR_SVG),
        (b"CBDT", COLOR_CBDT),
        (b"sbix", COLOR_SBIX),
    ] {
        if has_table(font, tag) {
            m.color_flags |= flag;
        }
    }

    m.axes = font
        .axes()
        .iter()
        .take(MAX_AXES)
        .map(|a| Axis {
            tag: a.tag().to_string(),
            min: a.min_value(),
            default: a.default_value(),
            max: a.max_value(),
        })
        .collect();
    m.instance_count = font.named_instances().len() as u32;
    for inst in font.named_instances().iter().take(MAX_INSTANCES) {
        let label = name(font, inst.subfamily_name_id(), 64);
        if !label.is_empty() {
            m.instances.push((label, inst.user_coords().take(MAX_AXES).collect()));
        }
    }

    let mut features = BTreeSet::new();
    if let Ok(gsub) = font.gsub() {
        if let Ok(list) = gsub.feature_list() {
            for r in list.feature_records().iter().take(MAX_FEATURES) {
                features.insert(r.feature_tag().to_string());
            }
        }
    }
    if let Ok(gpos) = font.gpos() {
        if let Ok(list) = gpos.feature_list() {
            for r in list.feature_records().iter().take(MAX_FEATURES) {
                features.insert(r.feature_tag().to_string());
            }
        }
    }
    m.features = features.into_iter().collect();

    let (coverage, count) = coverage(font);
    m.coverage = coverage;
    m.codepoint_count = count;
    m.scripts = crate::facets::scripts(&m.coverage);
    m.langs = crate::facets::languages(&m.coverage, m.scripts);
    m.class = crate::facets::classify(
        &m.panose,
        m.family_class,
        m.monospace,
        m.scripts,
        &m.family,
        font.charmap().is_symbol(),
    );
    if m.class == crate::facets::CLASS_UNKNOWN {
        m.class = class_from_shape(font, m.weight);
    }

    Ok(m)
}

/// Bounding box of an outline, control points included.
#[derive(Default)]
struct Bounds {
    min: (f32, f32),
    max: (f32, f32),
    any: bool,
}

impl Bounds {
    fn add(&mut self, x: f32, y: f32) {
        if !self.any {
            (self.min, self.max, self.any) = ((x, y), (x, y), true);
        } else {
            self.min = (self.min.0.min(x), self.min.1.min(y));
            self.max = (self.max.0.max(x), self.max.1.max(y));
        }
    }
}

impl skrifa::outline::OutlinePen for Bounds {
    fn move_to(&mut self, x: f32, y: f32) {
        self.add(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.add(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.add(cx0, cy0);
        self.add(x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.add(cx0, cy0);
        self.add(cx1, cy1);
        self.add(x, y);
    }
    fn close(&mut self) {}
}

/// Serif or sans, guessed from the capital I when the font's own data says
/// nothing: with serifs the letter is much wider for its height than a bare
/// stem. The limit rises with the weight, because bold stems are wide too.
fn class_from_shape(font: &FontRef, weight: u16) -> u8 {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;
    let Some(glyph) = font.charmap().map('I').and_then(|g| font.outline_glyphs().get(g)) else {
        return crate::facets::CLASS_UNKNOWN;
    };
    let mut b = Bounds::default();
    if glyph.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut b).is_err() || !b.any {
        return crate::facets::CLASS_UNKNOWN;
    }
    let (w, h) = (b.max.0 - b.min.0, b.max.1 - b.min.1);
    if h <= 0.0 || w <= 0.0 {
        return crate::facets::CLASS_UNKNOWN;
    }
    let limit = 0.12 + 0.00035 * weight as f32;
    if w / h > limit {
        crate::facets::CLASS_SERIF
    } else {
        crate::facets::CLASS_SANS
    }
}

/// Collects the mapped code points into sorted ranges. A bit set keeps the
/// cost fixed whatever a malformed cmap claims.
fn coverage(font: &FontRef) -> (Vec<(u32, u32)>, u32) {
    const LIMIT: u32 = 0x11_0000;
    let mut bits = vec![0u64; (LIMIT as usize) / 64];
    for (cp, _gid) in font.charmap().mappings().take(MAX_MAPPINGS) {
        if cp < LIMIT {
            bits[(cp / 64) as usize] |= 1u64 << (cp % 64);
        }
    }
    let mut ranges = Vec::new();
    let mut count = 0u32;
    let mut start: Option<u32> = None;
    for (w, word) in bits.iter().enumerate() {
        let base = (w as u32) * 64;
        if *word == 0 {
            if let Some(s) = start.take() {
                ranges.push((s, base - 1));
            }
            continue;
        }
        count += word.count_ones();
        if *word == u64::MAX {
            if start.is_none() {
                start = Some(base);
            }
            continue;
        }
        for b in 0..64u32 {
            let set = word & (1u64 << b) != 0;
            match (set, start) {
                (true, None) => start = Some(base + b),
                (false, Some(s)) => {
                    ranges.push((s, base + b - 1));
                    start = None;
                }
                _ => {}
            }
        }
    }
    if let Some(s) = start {
        ranges.push((s, LIMIT - 1));
    }
    (ranges, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_garbage() {
        assert!(parse_guarded(b"").is_err());
        assert!(parse_guarded(b"hello world, not a font at all").is_err());
        assert!(parse_guarded(&[0u8; 4096]).is_err());
        assert!(parse_guarded(b"wOF2\0\0\0\0\0\0\0\0\0\0\0\0\xff\xff\xff\xff").is_err());
    }

    #[test]
    fn coverage_blob_round_trip() {
        let m = FaceMeta {
            coverage: vec![(0x20, 0x7e), (0xa0, 0xff), (0x1f600, 0x1f64f)],
            ..Default::default()
        };
        assert_eq!(coverage_from_blob(&m.coverage_blob()), m.coverage);
    }

    #[test]
    fn reads_a_system_font() {
        let path = std::path::Path::new(r"C:\Windows\Fonts\arial.ttf");
        let Ok(data) = std::fs::read(path) else { return };
        let meta = parse_guarded(&data).expect("arial parses");
        assert_eq!(meta.format, Format::Ttf);
        let f = &meta.faces[0];
        assert_eq!(f.family, "Arial");
        assert_eq!(f.weight, 400);
        assert!(!f.monospace);
        assert!(f.codepoint_count > 1000);
        assert!(f.coverage.iter().any(|(a, b)| *a <= 0x41 && 0x41 <= *b));
        assert!(!f.features.is_empty());
    }
}
