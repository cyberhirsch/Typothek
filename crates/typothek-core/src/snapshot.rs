//! The in-memory snapshot of the library, loaded once at start-up.
//!
//! One compact record per face, grouped into families and sorted the way the
//! list shows them. Browsing and filtering read this, never the database.
//! Large per-face data (coverage, license text) stays in the database.

use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::db::Db;
use crate::parse::Format;
use crate::Result;

pub const FLAG_MONOSPACE: u16 = 1 << 0;
pub const FLAG_VARIABLE: u16 = 1 << 1;
pub const FLAG_COLOR: u16 = 1 << 2;
/// Another file with the same content comes earlier in the library.
pub const FLAG_DUPLICATE: u16 = 1 << 3;

#[derive(Debug, Clone)]
pub struct FaceRecord {
    pub face_id: i64,
    pub file_id: i64,
    pub source_id: i64,
    /// Index into [`Snapshot::families`].
    pub family: u32,
    /// Index into [`Snapshot::paths`].
    pub path: u32,
    pub face_index: u32,
    pub style: Box<str>,
    pub weight: u16,
    /// Width in percent of normal.
    pub width: f32,
    pub slant: u8,
    pub format: Format,
    pub flags: u16,
    pub color_flags: u8,
    pub fs_type: u16,
    pub family_class: i16,
    pub panose: [u8; 10],
    pub codepoint_count: u32,
    /// Bit mask over `facets::SCRIPTS`.
    pub scripts: u64,
    /// Bit mask over `facets::LANGUAGES`.
    pub langs: u64,
    /// Appearance class, `facets::CLASS_*`.
    pub class: u8,
    /// x-height as a fraction of the em; 0 if the font does not say.
    pub x_ratio: f32,
    /// Axes present: 1 weight, 2 width, 4 slant or italic, 8 optical size,
    /// 16 any other.
    pub axes: u8,
    /// When the file was first seen, seconds since 1970.
    pub added_at: i64,
    /// Index into [`Snapshot::strings`].
    pub designer: u32,
    /// Index into [`Snapshot::strings`].
    pub foundry: u32,
    /// License class, index into `license::CLASSES`.
    pub license: u8,
}

impl FaceRecord {
    pub fn is_duplicate(&self) -> bool {
        self.flags & FLAG_DUPLICATE != 0
    }
}

#[derive(Debug, Clone)]
pub struct FamilyRecord {
    pub id: i64,
    pub name: Box<str>,
    /// This family's faces in [`Snapshot::faces`].
    pub faces: Range<usize>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    /// Sorted by name, case-insensitive.
    pub families: Vec<FamilyRecord>,
    /// Grouped by family; inside a family by width, weight, slant.
    pub faces: Vec<FaceRecord>,
    /// File paths; a collection's faces share one entry.
    pub paths: Vec<Box<str>>,
    /// Content hash per entry of `paths`.
    pub hashes: Vec<Option<[u8; 32]>>,
    /// Designer and foundry names; entry 0 is the empty string.
    pub strings: Vec<Box<str>>,
    pub load_time: Duration,
}

impl Snapshot {
    pub fn load(db: &Db) -> Result<Snapshot> {
        let started = Instant::now();
        let mut snap = Snapshot::default();
        let mut st = db.conn.prepare(
            "SELECT fa.id, fa.file_id, fi.source_id, fa.family_id, fm.name, fi.path,
                    fa.face_index, fa.style, fa.weight, fa.width, fa.slant, fi.format,
                    fa.monospace, fa.axes <> '', fa.color_flags, fa.fs_type, fa.family_class,
                    fa.panose, fa.codepoint_count, fi.hash, fa.scripts, fa.langs, fa.class,
                    fa.x_height, fa.units_per_em, fa.axes, fi.added_at, fa.designer,
                    fa.manufacturer, fa.vendor, fi.license_class
             FROM faces fa
             JOIN files fi ON fi.id = fa.file_id
             JOIN families fm ON fm.id = fa.family_id
             ORDER BY fm.name COLLATE NOCASE, fm.id, fa.width, fa.weight, fa.slant, fa.file_id,
                      fa.face_index",
        )?;
        let mut rows = st.query([])?;

        let mut path_of_file: HashMap<i64, u32> = HashMap::new();
        let mut string_ids: HashMap<String, u32> = HashMap::new();
        snap.strings.push("".into());
        string_ids.insert(String::new(), 0);
        let mut intern = |s: String, strings: &mut Vec<Box<str>>| -> u32 {
            if let Some(i) = string_ids.get(&s) {
                return *i;
            }
            let i = strings.len() as u32;
            strings.push(s.clone().into_boxed_str());
            string_ids.insert(s, i);
            i
        };
        // First file seen for each content hash.
        let mut first_file: HashMap<[u8; 32], i64> = HashMap::new();
        let mut hashes: Vec<Option<[u8; 32]>> = Vec::new();
        let mut current_family: Option<i64> = None;

        while let Some(r) = rows.next()? {
            let file_id: i64 = r.get(1)?;
            let family_id: i64 = r.get(3)?;
            if current_family != Some(family_id) {
                current_family = Some(family_id);
                let at = snap.faces.len();
                snap.families.push(FamilyRecord {
                    id: family_id,
                    name: r.get::<_, String>(4)?.into_boxed_str(),
                    faces: at..at,
                });
            }
            let hash: Option<[u8; 32]> = r
                .get_ref(19)?
                .as_blob_or_null()
                .ok()
                .flatten()
                .and_then(|b| b.try_into().ok());
            let path = match path_of_file.get(&file_id) {
                Some(i) => *i,
                None => {
                    let i = snap.paths.len() as u32;
                    snap.paths.push(r.get::<_, String>(5)?.into_boxed_str());
                    snap.hashes.push(hash);
                    path_of_file.insert(file_id, i);
                    i
                }
            };
            let upem: f32 = r.get::<_, f64>(24)? as f32;
            let x_height: f32 = r.get::<_, f64>(23)? as f32;
            let mut axes = 0u8;
            for part in r.get_ref(25)?.as_str().unwrap_or("").split(';') {
                axes |= match part.split(':').next().unwrap_or("") {
                    "" => 0,
                    "wght" => 1,
                    "wdth" => 2,
                    "slnt" | "ital" => 4,
                    "opsz" => 8,
                    _ => 16,
                };
            }
            let designer = intern(r.get(27)?, &mut snap.strings);
            let maker: String = r.get(28)?;
            let vendor: String = r.get(29)?;
            let foundry = intern(if maker.is_empty() { vendor.trim().to_string() } else { maker }, &mut snap.strings);
            let license = crate::license::class_index(r.get_ref(30)?.as_str().unwrap_or("unknown"));
            let mut flags = 0u16;
            if r.get::<_, bool>(12)? {
                flags |= FLAG_MONOSPACE;
            }
            if r.get::<_, bool>(13)? {
                flags |= FLAG_VARIABLE;
            }
            let color_flags: u8 = r.get(14)?;
            if color_flags != 0 {
                flags |= FLAG_COLOR;
            }
            let mut panose = [0u8; 10];
            let blob = r.get_ref(17)?.as_blob().unwrap_or(&[]);
            if blob.len() == 10 {
                panose.copy_from_slice(blob);
            }
            let format = r
                .get_ref(11)?
                .as_str()
                .ok()
                .and_then(Format::from_name)
                .unwrap_or(Format::Ttf);

            snap.faces.push(FaceRecord {
                face_id: r.get(0)?,
                file_id,
                source_id: r.get(2)?,
                family: (snap.families.len() - 1) as u32,
                path,
                face_index: r.get(6)?,
                style: r.get::<_, String>(7)?.into_boxed_str(),
                weight: r.get(8)?,
                width: r.get::<_, f64>(9)? as f32,
                slant: r.get(10)?,
                format,
                flags,
                color_flags,
                fs_type: r.get(15)?,
                family_class: r.get(16)?,
                panose,
                codepoint_count: r.get(18)?,
                scripts: r.get::<_, i64>(20)? as u64,
                langs: r.get::<_, i64>(21)? as u64,
                class: r.get(22)?,
                x_ratio: if upem > 0.0 && x_height > 0.0 { x_height / upem } else { 0.0 },
                axes,
                added_at: r.get(26)?,
                designer,
                foundry,
                license,
            });
            hashes.push(hash);
            snap.families.last_mut().unwrap().faces.end = snap.faces.len();
        }

        // The copy with the lowest file id is the original; the rest are
        // duplicates.
        for (face, hash) in snap.faces.iter().zip(&hashes) {
            if let Some(h) = hash {
                let e = first_file.entry(*h).or_insert(face.file_id);
                if face.file_id < *e {
                    *e = face.file_id;
                }
            }
        }
        for (face, hash) in snap.faces.iter_mut().zip(&hashes) {
            if let Some(h) = hash {
                if first_file[h] != face.file_id {
                    face.flags |= FLAG_DUPLICATE;
                }
            }
        }

        snap.load_time = started.elapsed();
        Ok(snap)
    }

    pub fn hash(&self, face: &FaceRecord) -> Option<&[u8; 32]> {
        self.hashes[face.path as usize].as_ref()
    }

    pub fn path(&self, face: &FaceRecord) -> &str {
        &self.paths[face.path as usize]
    }

    pub fn family(&self, face: &FaceRecord) -> &FamilyRecord {
        &self.families[face.family as usize]
    }

    /// Rough size of the snapshot in memory, in bytes.
    pub fn memory_bytes(&self) -> usize {
        use std::mem::size_of;
        self.faces.len() * size_of::<FaceRecord>()
            + self.faces.iter().map(|f| f.style.len()).sum::<usize>()
            + self.families.len() * size_of::<FamilyRecord>()
            + self.families.iter().map(|f| f.name.len()).sum::<usize>()
            + self.paths.iter().map(|p| p.len() + size_of::<Box<str>>()).sum::<usize>()
    }
}
