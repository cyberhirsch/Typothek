//! The library database (SQLite).
//!
//! Scan results (`files`, `faces`, `families`) can be rebuilt from disk at
//! any time. User data (tags, lists, license corrections, activations) is
//! keyed by family name and file content hash, so it survives a rescan and
//! moving the font files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::{now_secs, Result};

pub const SCHEMA_VERSION: i64 = 2;

/// Tables added after schema version 2. They are created when missing, so
/// an existing library gains them without a new schema version and an older
/// build can still open it.
const LATER_TABLES: &str = "
CREATE TABLE IF NOT EXISTS ratings (
    family_name TEXT PRIMARY KEY,
    stars       INTEGER NOT NULL
) WITHOUT ROWID;
";

const SCHEMA: &str = r#"
CREATE TABLE sources (
    id           INTEGER PRIMARY KEY,
    path         TEXT NOT NULL UNIQUE,
    kind         TEXT NOT NULL,              -- system | user | folder
    read_only    INTEGER NOT NULL DEFAULT 0,
    enabled      INTEGER NOT NULL DEFAULT 1,
    added_at     INTEGER NOT NULL,
    last_scan_at INTEGER
);

CREATE TABLE files (
    id         INTEGER PRIMARY KEY,
    source_id  INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    path       TEXT NOT NULL UNIQUE,
    size       INTEGER NOT NULL,
    mtime      INTEGER NOT NULL,             -- nanoseconds since 1970
    hash       BLOB,                         -- BLAKE3 of the content
    format     TEXT,                         -- ttf | otf | ttc | otc | woff | woff2
    status     TEXT NOT NULL,                -- ok | error
    error      TEXT,
    scanned_at INTEGER NOT NULL,
    added_at   INTEGER NOT NULL,             -- first time this path was seen
    license_class  TEXT NOT NULL DEFAULT 'unknown',
    license_origin TEXT NOT NULL DEFAULT '',
    license_conf   REAL NOT NULL DEFAULT 0
);

-- Survives a rescan, so "date added" does not move when a file changes.
CREATE TABLE first_seen (
    path TEXT PRIMARY KEY,
    at   INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX files_hash ON files(hash);
CREATE INDEX files_source ON files(source_id);

CREATE TABLE families (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE faces (
    id              INTEGER PRIMARY KEY,
    file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    face_index      INTEGER NOT NULL,
    family_id       INTEGER NOT NULL REFERENCES families(id),
    style           TEXT NOT NULL,
    full_name       TEXT NOT NULL,
    postscript_name TEXT NOT NULL,
    weight          INTEGER NOT NULL,
    width           REAL NOT NULL,
    slant           INTEGER NOT NULL,        -- 0 normal, 1 italic, 2 oblique
    monospace       INTEGER NOT NULL,
    panose          BLOB NOT NULL,
    family_class    INTEGER NOT NULL,
    fs_type         INTEGER NOT NULL,
    vendor          TEXT NOT NULL,
    units_per_em    INTEGER NOT NULL,
    x_height        INTEGER NOT NULL,
    cap_height      INTEGER NOT NULL,
    glyph_count     INTEGER NOT NULL,
    color_flags     INTEGER NOT NULL,        -- 1 COLR, 2 SVG, 4 CBDT, 8 sbix
    axes            TEXT NOT NULL,           -- wght:100:400:900;...
    instance_count  INTEGER NOT NULL,
    features        TEXT NOT NULL,           -- space-separated tags
    coverage        BLOB NOT NULL,           -- u32 LE pairs (first, last)
    codepoint_count INTEGER NOT NULL,
    designer        TEXT NOT NULL,
    manufacturer    TEXT NOT NULL,
    version         TEXT NOT NULL,
    copyright       TEXT NOT NULL,
    license_text    TEXT NOT NULL,
    license_url     TEXT NOT NULL,
    scripts         INTEGER NOT NULL DEFAULT 0,  -- bit mask, facets::SCRIPTS
    langs           INTEGER NOT NULL DEFAULT 0,  -- bit mask, facets::LANGUAGES
    class           INTEGER NOT NULL DEFAULT 0,  -- facets::CLASS_*
    instances       TEXT NOT NULL DEFAULT '',    -- Bold=700,100|Light=300,100
    UNIQUE (file_id, face_index)
);
CREATE INDEX faces_family ON faces(family_id);

-- User data -----------------------------------------------------------

CREATE TABLE tag_groups (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE,
    position INTEGER NOT NULL DEFAULT 0,
    shipped  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE tags (
    id       INTEGER PRIMARY KEY,
    group_id INTEGER REFERENCES tag_groups(id) ON DELETE SET NULL,
    name     TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    UNIQUE (group_id, name)
);

CREATE TABLE family_tags (
    family_name TEXT NOT NULL,
    tag_id      INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    origin      TEXT NOT NULL DEFAULT 'user',  -- user | seed | computed
    weight      INTEGER,
    PRIMARY KEY (family_name, tag_id)
) WITHOUT ROWID;

CREATE TABLE face_tag_overrides (
    file_hash  BLOB NOT NULL,
    face_index INTEGER NOT NULL,
    tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    present    INTEGER NOT NULL,
    PRIMARY KEY (file_hash, face_index, tag_id)
) WITHOUT ROWID;

CREATE TABLE lists (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL,                -- favorites | list | project | smart
    name       TEXT NOT NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    notes      TEXT,
    folder     TEXT,
    filter     TEXT,                         -- saved filter of a smart list
    created_at INTEGER NOT NULL
);

CREATE TABLE list_items (
    list_id     INTEGER NOT NULL REFERENCES lists(id) ON DELETE CASCADE,
    family_name TEXT NOT NULL,
    file_hash   BLOB,                        -- NULL: the whole family
    face_index  INTEGER,
    position    INTEGER NOT NULL DEFAULT 0,
    added_at    INTEGER NOT NULL
);
CREATE UNIQUE INDEX list_items_key
    ON list_items(list_id, family_name, ifnull(file_hash, x''), ifnull(face_index, -1));

CREATE TABLE license_overrides (
    id          INTEGER PRIMARY KEY,
    scope       TEXT NOT NULL,               -- file | folder | foundry
    scope_value TEXT NOT NULL,
    class       TEXT NOT NULL,
    note        TEXT,
    UNIQUE (scope, scope_value)
);

CREATE TABLE activations (
    path         TEXT PRIMARY KEY,
    file_hash    BLOB,
    mode         TEXT NOT NULL,              -- session | permanent
    reg_name     TEXT,                       -- registry value name, permanent mode
    activated_at INTEGER NOT NULL
) WITHOUT ROWID;

-- The user's correction of the computed appearance class.
CREATE TABLE family_class (
    family_name TEXT PRIMARY KEY,
    class       INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE recent (
    family_name TEXT PRIMARY KEY,
    used_at     INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;
"#;

#[derive(Debug, Clone)]
pub struct Source {
    pub id: i64,
    pub path: PathBuf,
    pub kind: String,
    pub read_only: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct KnownFile {
    pub id: i64,
    pub size: i64,
    pub mtime: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub sources: i64,
    pub files_ok: i64,
    pub files_failed: i64,
    pub faces: i64,
    pub families: i64,
    pub variable_faces: i64,
    pub color_faces: i64,
    pub monospace_faces: i64,
    /// Sets of files with the same content.
    pub duplicate_groups: i64,
    /// Files beyond the first in those sets.
    pub duplicate_extra_files: i64,
    pub by_format: Vec<(String, i64)>,
}

#[derive(Debug, Clone, Default)]
pub struct FaceDetails {
    pub full_name: String,
    pub postscript_name: String,
    pub designer: String,
    pub manufacturer: String,
    pub version: String,
    pub copyright: String,
    pub license_text: String,
    pub license_url: String,
    pub vendor: String,
    pub glyph_count: u32,
    pub units_per_em: u16,
    pub axes: Vec<crate::parse::Axis>,
    pub features: Vec<String>,
    pub coverage: Vec<(u32, u32)>,
    pub instance_count: u32,
    pub x_height: i16,
    pub cap_height: i16,
    pub instances: Vec<(String, Vec<f32>)>,
}

/// Reads the axes text written by `FaceMeta::axes_text`.
fn parse_axes(text: &str) -> Vec<crate::parse::Axis> {
    text.split(';')
        .filter_map(|part| {
            let mut it = part.split(':');
            Some(crate::parse::Axis {
                tag: it.next().filter(|t| !t.is_empty())?.to_string(),
                min: it.next()?.parse().ok()?,
                default: it.next()?.parse().ok()?,
                max: it.next()?.parse().ok()?,
            })
        })
        .collect()
}

pub struct Db {
    pub conn: Connection,
}

impl Db {
    /// `%APPDATA%\Typothek\typothek.db`
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Typothek").join("typothek.db")
    }

    pub fn open(path: &Path) -> Result<Db> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match version {
            0 | 1 => {
                // Version 1 held scan results only (no user data could be
                // written yet), so it is rebuilt rather than migrated.
                if version == 1 {
                    let tables: Vec<String> = conn
                        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
                        .query_map([], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    conn.pragma_update(None, "foreign_keys", "OFF")?;
                    for t in tables {
                        conn.execute_batch(&format!("DROP TABLE IF EXISTS \"{t}\";"))?;
                    }
                    conn.pragma_update(None, "foreign_keys", "ON")?;
                }
                conn.execute_batch(&format!(
                    "BEGIN;\n{SCHEMA}\nPRAGMA user_version = {SCHEMA_VERSION};\nCOMMIT;"
                ))?;
                conn.execute_batch(LATER_TABLES)?;
                let db = Db { conn };
                crate::user::seed_tags(&db)?;
                return Ok(db);
            }
            SCHEMA_VERSION => {}
            v => {
                return Err(crate::Error::Other(format!(
                    "database has schema version {v}; this build understands {SCHEMA_VERSION}"
                )))
            }
        }
        conn.execute_batch(LATER_TABLES)?;
        Ok(Db { conn })
    }

    /// Adds Windows' system and per-user font folders as read-only sources.
    pub fn ensure_default_sources(&self) -> Result<()> {
        if let Some(windir) = std::env::var_os("WINDIR") {
            self.add_source(&PathBuf::from(windir).join("Fonts"), "system", true)?;
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local).join(r"Microsoft\Windows\Fonts");
            self.add_source(&p, "user", true)?;
        }
        Ok(())
    }

    /// Adds a source folder, or returns the id of the existing one.
    pub fn add_source(&self, path: &Path, kind: &str, read_only: bool) -> Result<i64> {
        let text = path_text(path);
        self.conn.execute(
            "INSERT INTO sources(path, kind, read_only, added_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO NOTHING",
            params![text, kind, read_only, now_secs()],
        )?;
        Ok(self
            .conn
            .query_row("SELECT id FROM sources WHERE path = ?1", [text], |r| {
                r.get(0)
            })?)
    }

    /// Removes a source and everything indexed from it. User data stays.
    pub fn remove_source(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM sources WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut st = self
            .conn
            .prepare("SELECT id, path, kind, read_only, enabled FROM sources ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
                kind: r.get(2)?,
                read_only: r.get(3)?,
                enabled: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Files already indexed for a source, by path.
    pub fn known_files(&self, source_id: i64) -> Result<HashMap<String, KnownFile>> {
        let mut st = self
            .conn
            .prepare("SELECT path, id, size, mtime FROM files WHERE source_id = ?1")?;
        let rows = st.query_map([source_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                KnownFile {
                    id: r.get(1)?,
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn stats(&self) -> Result<Stats> {
        let one = |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, [], |r| r.get(0))?) };
        let mut s = Stats {
            sources: one("SELECT count(*) FROM sources")?,
            files_ok: one("SELECT count(*) FROM files WHERE status = 'ok'")?,
            files_failed: one("SELECT count(*) FROM files WHERE status <> 'ok'")?,
            faces: one("SELECT count(*) FROM faces")?,
            families: one("SELECT count(DISTINCT family_id) FROM faces")?,
            variable_faces: one("SELECT count(*) FROM faces WHERE axes <> ''")?,
            color_faces: one("SELECT count(*) FROM faces WHERE color_flags <> 0")?,
            monospace_faces: one("SELECT count(*) FROM faces WHERE monospace <> 0")?,
            ..Default::default()
        };
        let (groups, extra): (i64, i64) = self.conn.query_row(
            "SELECT count(*), ifnull(sum(n - 1), 0) FROM
               (SELECT count(*) AS n FROM files WHERE hash IS NOT NULL AND status = 'ok'
                GROUP BY hash HAVING n > 1)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        s.duplicate_groups = groups;
        s.duplicate_extra_files = extra;
        let mut st = self.conn.prepare(
            "SELECT format, count(*) FROM files WHERE status = 'ok' GROUP BY format ORDER BY 2 DESC",
        )?;
        s.by_format = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(s)
    }

    /// Files that could not be read, with the reason.
    pub fn failed_files(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT path, ifnull(error, '') FROM files WHERE status <> 'ok' ORDER BY path",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Sets of paths whose files have the same content.
    pub fn duplicates(&self) -> Result<Vec<Vec<String>>> {
        let mut st = self.conn.prepare(
            "SELECT hash, path FROM files
             WHERE status = 'ok' AND hash IN
               (SELECT hash FROM files WHERE hash IS NOT NULL AND status = 'ok'
                GROUP BY hash HAVING count(*) > 1)
             ORDER BY hash, id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)))?;
        let mut out: Vec<Vec<String>> = Vec::new();
        let mut last: Option<Vec<u8>> = None;
        for row in rows {
            let (hash, path) = row?;
            if last.as_ref() != Some(&hash) {
                out.push(Vec::new());
                last = Some(hash);
            }
            out.last_mut().unwrap().push(path);
        }
        Ok(out)
    }

    /// The data of one face that the snapshot leaves out.
    pub fn face_details(&self, face_id: i64) -> Result<Option<FaceDetails>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT full_name, postscript_name, designer, manufacturer, version, copyright,
                        license_text, license_url, vendor, glyph_count, units_per_em, axes,
                        features, coverage, instance_count, x_height, cap_height, instances
                 FROM faces WHERE id = ?1",
            )?
            .query_row([face_id], |r| {
                Ok(FaceDetails {
                    full_name: r.get(0)?,
                    postscript_name: r.get(1)?,
                    designer: r.get(2)?,
                    manufacturer: r.get(3)?,
                    version: r.get(4)?,
                    copyright: r.get(5)?,
                    license_text: r.get(6)?,
                    license_url: r.get(7)?,
                    vendor: r.get(8)?,
                    glyph_count: r.get(9)?,
                    units_per_em: r.get(10)?,
                    axes: parse_axes(&r.get::<_, String>(11)?),
                    features: r
                        .get::<_, String>(12)?
                        .split_whitespace()
                        .map(str::to_string)
                        .collect(),
                    coverage: crate::parse::coverage_from_blob(
                        r.get_ref(13)?.as_blob().unwrap_or(&[]),
                    ),
                    instance_count: r.get(14)?,
                    x_height: r.get(15)?,
                    cap_height: r.get(16)?,
                    instances: r
                        .get::<_, String>(17)?
                        .split('|')
                        .filter_map(|part| {
                            let (name, coords) = part.split_once('=')?;
                            Some((
                                name.to_string(),
                                coords.split(',').filter_map(|c| c.parse().ok()).collect(),
                            ))
                        })
                        .collect(),
                })
            })
            .optional()?)
    }

    /// License verdict stored for a file: class key, origin, confidence.
    pub fn file_license(&self, file_id: i64) -> Result<(String, String, f32)> {
        Ok(self.conn.query_row(
            "SELECT license_class, license_origin, license_conf FROM files WHERE id = ?1",
            [file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, f64>(2)? as f32)),
        )?)
    }

    /// Every path that holds the same content as this file, itself included.
    pub fn file_locations(&self, file_id: i64) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT path FROM files
             WHERE id = ?1 OR (hash IS NOT NULL AND hash = (SELECT hash FROM files WHERE id = ?1))
             ORDER BY id",
        )?;
        let rows = st.query_map([file_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Family id for a name, creating the family if needed.
    pub(crate) fn family_id(conn: &Connection, name: &str) -> rusqlite::Result<i64> {
        if let Some(id) = conn
            .prepare_cached("SELECT id FROM families WHERE name = ?1")?
            .query_row([name], |r| r.get(0))
            .optional()?
        {
            return Ok(id);
        }
        conn.prepare_cached("INSERT INTO families(name) VALUES (?1)")?
            .execute([name])?;
        Ok(conn.last_insert_rowid())
    }
}

pub(crate) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_schema_and_sources() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_source(Path::new(r"C:\Fonts"), "folder", false).unwrap();
        let b = db.add_source(Path::new(r"C:\Fonts"), "folder", false).unwrap();
        assert_eq!(a, b);
        assert_eq!(db.sources().unwrap().len(), 1);
        let s = db.stats().unwrap();
        assert_eq!((s.sources, s.faces), (1, 0));
    }

    #[test]
    fn reopens_existing_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("t.db");
        Db::open(&path).unwrap().ensure_default_sources().unwrap();
        let db = Db::open(&path).unwrap();
        assert!(db.sources().unwrap().iter().all(|s| s.read_only));
    }
}
