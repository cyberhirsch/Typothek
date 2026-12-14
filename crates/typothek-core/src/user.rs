//! The user's own data: tags, lists, projects, favorites, corrections and
//! settings. Everything is keyed by family name or file content hash, never
//! by a row of the scan tables, so it survives rescans and moved files.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::db::Db;
use crate::{now_secs, Error, Result};

/// The tag groups and tags Typothek ships with (PRD 5.3).
pub const SHIPPED_TAGS: &[(&str, &[&str])] = &[
    ("Feeling", &["Business", "Fancy", "Calm", "Playful", "Cute", "Artistic", "Vintage", "Loud",
        "Sophisticated", "Futuristic", "Active", "Stiff", "Innovative", "Happy", "Childlike",
        "Rugged", "Awkward", "Excited"]),
    ("Appearance", &["Holidays", "Techno", "Monospaced", "Blobby", "Marker", "Art Deco",
        "Art Nouveau", "Distressed", "Stencil", "Wood type", "Medieval", "Blackletter", "Pixel",
        "Not text", "Tuscan", "Wacky", "Shaded", "Inline"]),
    ("Calligraphy", &["All", "Handwritten", "Formal", "Informal", "Upright"]),
    ("Serif", &["All", "Transitional", "Slab", "Old Style", "Modern", "Humanist", "Scotch",
        "Fatface", "Didone"]),
    ("Sans Serif", &["All", "Humanist", "Geometric", "Neo Grotesque", "Rounded", "Superellipse",
        "Grotesque", "Glyphic"]),
    ("Seasonal", &["Lunar New Year", "Valentine's", "Holi", "Halloween", "Diwali", "Christmas",
        "Hanukkah", "Kwanzaa"]),
];

pub fn seed_tags(db: &Db) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    for (gi, (group, tags)) in SHIPPED_TAGS.iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO tag_groups(name, position, shipped) VALUES (?1, ?2, 1)",
            params![group, gi as i64],
        )?;
        let gid: i64 = tx.query_row("SELECT id FROM tag_groups WHERE name = ?1", [group], |r| r.get(0))?;
        for (ti, tag) in tags.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO tags(group_id, name, position) VALUES (?1, ?2, ?3)",
                params![gid, tag, ti as i64],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO lists(kind, name, position, created_at)
         SELECT 'favorites', 'Favorites', 0, ?1
         WHERE NOT EXISTS (SELECT 1 FROM lists WHERE kind = 'favorites')",
        [now_secs()],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct TagGroup {
    pub id: i64,
    pub name: String,
    pub shipped: bool,
}

#[derive(Debug, Clone)]
pub struct Tag {
    pub id: i64,
    pub group_id: Option<i64>,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct List {
    pub id: i64,
    /// favorites | list | project | smart
    pub kind: String,
    pub name: String,
    pub notes: String,
    pub folder: String,
    /// Saved filter of a smart list.
    pub filter: String,
}

/// Everything of the user's that the facet index needs, read in one go.
#[derive(Debug, Default, Clone)]
pub struct UserData {
    pub groups: Vec<TagGroup>,
    pub tags: Vec<Tag>,
    /// family name → tag ids
    pub family_tags: HashMap<String, Vec<i64>>,
    /// (file hash, face index) → (tag id, present)
    pub face_tags: HashMap<(Vec<u8>, u32), Vec<(i64, bool)>>,
    pub class_overrides: HashMap<String, u8>,
    pub lists: Vec<List>,
    /// list id → family names, in list order
    pub list_items: HashMap<i64, Vec<String>>,
    pub recent: HashMap<String, i64>,
    /// family name → stars, 1 to 5; unrated families are absent
    pub ratings: HashMap<String, u8>,
    /// (scope, value) → license class key
    pub license_overrides: Vec<(String, String, String)>,
    /// Paths Typothek has activated, with the mode.
    pub activations: HashMap<String, String>,
}

impl UserData {
    pub fn load(db: &Db) -> Result<UserData> {
        let c = &db.conn;
        let mut u = UserData::default();
        u.groups = c
            .prepare("SELECT id, name, shipped FROM tag_groups ORDER BY position, id")?
            .query_map([], |r| Ok(TagGroup { id: r.get(0)?, name: r.get(1)?, shipped: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?;
        u.tags = c
            .prepare("SELECT id, group_id, name FROM tags ORDER BY position, id")?
            .query_map([], |r| Ok(Tag { id: r.get(0)?, group_id: r.get(1)?, name: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let mut st = c.prepare("SELECT family_name, tag_id FROM family_tags")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.family_tags.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        let mut st = c.prepare("SELECT file_hash, face_index, tag_id, present FROM face_tag_overrides")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.face_tags.entry((r.get(0)?, r.get(1)?)).or_default().push((r.get(2)?, r.get(3)?));
        }
        let mut st = c.prepare("SELECT family_name, class FROM family_class")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.class_overrides.insert(r.get(0)?, r.get(1)?);
        }
        u.lists = c
            .prepare(
                "SELECT id, kind, name, ifnull(notes, ''), ifnull(folder, ''), ifnull(filter, '')
                 FROM lists ORDER BY position, id",
            )?
            .query_map([], |r| {
                Ok(List {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    notes: r.get(3)?,
                    folder: r.get(4)?,
                    filter: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut st = c.prepare("SELECT list_id, family_name FROM list_items ORDER BY list_id, position, rowid")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let items = u.list_items.entry(r.get(0)?).or_default();
            let name: String = r.get(1)?;
            if !items.contains(&name) {
                items.push(name);
            }
        }
        let mut st = c.prepare("SELECT family_name, used_at FROM recent")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.recent.insert(r.get(0)?, r.get(1)?);
        }
        let mut st = c.prepare("SELECT family_name, stars FROM ratings")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.ratings.insert(r.get(0)?, r.get::<_, i64>(1)?.clamp(1, 5) as u8);
        }
        u.license_overrides = c
            .prepare("SELECT scope, scope_value, class FROM license_overrides")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut st = c.prepare("SELECT path, mode FROM activations")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            u.activations.insert(r.get(0)?, r.get(1)?);
        }
        Ok(u)
    }

    pub fn favorites_id(&self) -> Option<i64> {
        self.lists.iter().find(|l| l.kind == "favorites").map(|l| l.id)
    }

    pub fn tag_name(&self, id: i64) -> Option<&str> {
        self.tags.iter().find(|t| t.id == id).map(|t| t.name.as_str())
    }
}

// --- tags -------------------------------------------------------------------

/// Adds or removes one tag on many families in one transaction.
pub fn set_family_tag(db: &Db, families: &[&str], tag_id: i64, present: bool) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    {
        let mut st = if present {
            tx.prepare("INSERT OR IGNORE INTO family_tags(family_name, tag_id, origin) VALUES (?1, ?2, 'user')")?
        } else {
            tx.prepare("DELETE FROM family_tags WHERE family_name = ?1 AND tag_id = ?2")?
        };
        for f in families {
            st.execute(params![f, tag_id])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// `present`: Some(true) adds the tag to this style only, Some(false) hides a
/// family tag on it, None removes the override.
pub fn set_face_tag(db: &Db, hash: &[u8], face_index: u32, tag_id: i64, present: Option<bool>) -> Result<()> {
    match present {
        Some(p) => db.conn.execute(
            "INSERT INTO face_tag_overrides(file_hash, face_index, tag_id, present) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT DO UPDATE SET present = excluded.present",
            params![hash, face_index, tag_id, p],
        )?,
        None => db.conn.execute(
            "DELETE FROM face_tag_overrides WHERE file_hash = ?1 AND face_index = ?2 AND tag_id = ?3",
            params![hash, face_index, tag_id],
        )?,
    };
    Ok(())
}

pub fn create_group(db: &Db, name: &str) -> Result<i64> {
    db.conn.execute(
        "INSERT INTO tag_groups(name, position) VALUES (?1, (SELECT ifnull(max(position), 0) + 1 FROM tag_groups))",
        [name.trim()],
    )?;
    Ok(db.conn.last_insert_rowid())
}

pub fn rename_group(db: &Db, id: i64, name: &str) -> Result<()> {
    db.conn.execute("UPDATE tag_groups SET name = ?2 WHERE id = ?1", params![id, name.trim()])?;
    Ok(())
}

/// Deletes a group and its tags.
pub fn delete_group(db: &Db, id: i64) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    tx.execute("DELETE FROM tags WHERE group_id = ?1", [id])?;
    tx.execute("DELETE FROM tag_groups WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(())
}

pub fn create_tag(db: &Db, group_id: i64, name: &str) -> Result<i64> {
    db.conn.execute(
        "INSERT INTO tags(group_id, name, position)
         VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM tags WHERE group_id = ?1))",
        params![group_id, name.trim()],
    )?;
    Ok(db.conn.last_insert_rowid())
}

pub fn rename_tag(db: &Db, id: i64, name: &str) -> Result<()> {
    db.conn.execute("UPDATE tags SET name = ?2 WHERE id = ?1", params![id, name.trim()])?;
    Ok(())
}

pub fn delete_tag(db: &Db, id: i64) -> Result<()> {
    db.conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
    Ok(())
}

/// Moves a tag to another group.
pub fn move_tag(db: &Db, id: i64, group_id: i64) -> Result<()> {
    db.conn.execute("UPDATE tags SET group_id = ?2 WHERE id = ?1", params![id, group_id])?;
    Ok(())
}

/// Gives every family tagged `from` the tag `into`, then deletes `from`.
pub fn merge_tags(db: &Db, from: i64, into: i64) -> Result<()> {
    if from == into {
        return Ok(());
    }
    let tx = db.conn.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO family_tags(family_name, tag_id, origin, weight)
         SELECT family_name, ?2, origin, weight FROM family_tags WHERE tag_id = ?1",
        params![from, into],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO face_tag_overrides(file_hash, face_index, tag_id, present)
         SELECT file_hash, face_index, ?2, present FROM face_tag_overrides WHERE tag_id = ?1",
        params![from, into],
    )?;
    tx.execute("DELETE FROM tags WHERE id = ?1", [from])?;
    tx.commit()?;
    Ok(())
}

pub fn set_family_class(db: &Db, family: &str, class: Option<u8>) -> Result<()> {
    match class {
        Some(c) => db.conn.execute(
            "INSERT INTO family_class(family_name, class) VALUES (?1, ?2)
             ON CONFLICT DO UPDATE SET class = excluded.class",
            params![family, c],
        )?,
        None => db.conn.execute("DELETE FROM family_class WHERE family_name = ?1", [family])?,
    };
    Ok(())
}

// --- lists, favorites, projects ----------------------------------------------

pub fn create_list(db: &Db, kind: &str, name: &str, filter: &str) -> Result<i64> {
    db.conn.execute(
        "INSERT INTO lists(kind, name, position, filter, created_at)
         VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM lists), ?3, ?4)",
        params![kind, name.trim(), filter, now_secs()],
    )?;
    Ok(db.conn.last_insert_rowid())
}

pub fn rename_list(db: &Db, id: i64, name: &str) -> Result<()> {
    db.conn.execute("UPDATE lists SET name = ?2 WHERE id = ?1", params![id, name.trim()])?;
    Ok(())
}

pub fn set_list_details(db: &Db, id: i64, notes: &str, folder: &str) -> Result<()> {
    db.conn.execute("UPDATE lists SET notes = ?2, folder = ?3 WHERE id = ?1", params![id, notes, folder])?;
    Ok(())
}

pub fn delete_list(db: &Db, id: i64) -> Result<()> {
    db.conn.execute("DELETE FROM lists WHERE id = ?1 AND kind <> 'favorites'", [id])?;
    Ok(())
}

/// Moves a list one place up (-1) or down (+1) among lists of its kind.
pub fn move_list(db: &Db, id: i64, delta: i32) -> Result<()> {
    let kind: String = db.conn.query_row("SELECT kind FROM lists WHERE id = ?1", [id], |r| r.get(0))?;
    let mut ids: Vec<i64> = db
        .conn
        .prepare("SELECT id FROM lists WHERE kind = ?1 ORDER BY position, id")?
        .query_map([&kind], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let Some(i) = ids.iter().position(|x| *x == id) else { return Ok(()) };
    let j = i as i32 + delta;
    if j < 0 || j as usize >= ids.len() {
        return Ok(());
    }
    ids.swap(i, j as usize);
    let tx = db.conn.unchecked_transaction()?;
    for (pos, lid) in ids.iter().enumerate() {
        tx.execute("UPDATE lists SET position = ?2 WHERE id = ?1", params![lid, pos as i64])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn add_to_list(db: &Db, list_id: i64, families: &[&str]) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    {
        let mut st = tx.prepare(
            "INSERT OR IGNORE INTO list_items(list_id, family_name, position, added_at)
             VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM list_items WHERE list_id = ?1), ?3)",
        )?;
        for f in families {
            st.execute(params![list_id, f, now_secs()])?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn remove_from_list(db: &Db, list_id: i64, families: &[&str]) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    for f in families {
        tx.execute("DELETE FROM list_items WHERE list_id = ?1 AND family_name = ?2", params![list_id, f])?;
    }
    tx.commit()?;
    Ok(())
}

/// Moves a family one place up (-1) or down (+1) inside a list.
pub fn move_in_list(db: &Db, list_id: i64, family: &str, delta: i32) -> Result<()> {
    let mut names: Vec<String> = db
        .conn
        .prepare("SELECT family_name FROM list_items WHERE list_id = ?1 ORDER BY position, rowid")?
        .query_map([list_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let Some(i) = names.iter().position(|n| n == family) else { return Ok(()) };
    let j = i as i32 + delta;
    if j < 0 || j as usize >= names.len() {
        return Ok(());
    }
    names.swap(i, j as usize);
    let tx = db.conn.unchecked_transaction()?;
    for (pos, n) in names.iter().enumerate() {
        tx.execute(
            "UPDATE list_items SET position = ?3 WHERE list_id = ?1 AND family_name = ?2",
            params![list_id, n, pos as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Rates families with 1 to 5 stars; `None` removes the rating.
pub fn set_rating(db: &Db, families: &[&str], stars: Option<u8>) -> Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    for f in families {
        match stars {
            Some(n) => tx.execute(
                "INSERT OR REPLACE INTO ratings(family_name, stars) VALUES (?1, ?2)",
                params![f, n.clamp(1, 5) as i64],
            )?,
            None => tx.execute("DELETE FROM ratings WHERE family_name = ?1", [f])?,
        };
    }
    tx.commit()?;
    Ok(())
}

pub fn touch_recent(db: &Db, family: &str) -> Result<()> {
    db.conn.execute(
        "INSERT INTO recent(family_name, used_at) VALUES (?1, ?2)
         ON CONFLICT DO UPDATE SET used_at = excluded.used_at",
        params![family, now_secs()],
    )?;
    Ok(())
}

// --- license corrections, settings ---------------------------------------------

/// `scope`: file (value = hex content hash), folder (value = path prefix) or
/// foundry (value = foundry name). `class` None removes the correction.
pub fn set_license_override(db: &Db, scope: &str, value: &str, class: Option<&str>) -> Result<()> {
    match class {
        Some(c) => db.conn.execute(
            "INSERT INTO license_overrides(scope, scope_value, class) VALUES (?1, ?2, ?3)
             ON CONFLICT(scope, scope_value) DO UPDATE SET class = excluded.class",
            params![scope, value, c],
        )?,
        None => db.conn.execute(
            "DELETE FROM license_overrides WHERE scope = ?1 AND scope_value = ?2",
            params![scope, value],
        )?,
    };
    Ok(())
}

pub fn setting(db: &Db, key: &str) -> Option<String> {
    db.conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

pub fn set_setting(db: &Db, key: &str, value: &str) -> Result<()> {
    db.conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

// --- export and import -----------------------------------------------------------

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Tags, lists, projects and corrections as one JSON document.
pub fn export_json(db: &Db) -> Result<String> {
    let u = UserData::load(db)?;
    let group_name = |id: Option<i64>| {
        u.groups.iter().find(|g| Some(g.id) == id).map(|g| g.name.clone()).unwrap_or_default()
    };
    let tag_ref = |id: i64| {
        u.tags.iter().find(|t| t.id == id).map(|t| json!([group_name(t.group_id), t.name]))
    };
    let groups: Vec<Value> = u
        .groups
        .iter()
        .map(|g| {
            let tags: Vec<&str> =
                u.tags.iter().filter(|t| t.group_id == Some(g.id)).map(|t| t.name.as_str()).collect();
            json!({ "name": g.name, "tags": tags })
        })
        .collect();
    let mut family_tags: Vec<Value> = u
        .family_tags
        .iter()
        .map(|(fam, ids)| json!({ "family": fam, "tags": ids.iter().filter_map(|i| tag_ref(*i)).collect::<Vec<_>>() }))
        .collect();
    family_tags.sort_by_key(|v| v["family"].as_str().unwrap_or("").to_string());
    let face_tags: Vec<Value> = u
        .face_tags
        .iter()
        .flat_map(|((hash, idx), tags)| {
            tags.iter().filter_map(|(id, present)| {
                Some(json!({ "file": hex(hash), "face": idx, "tag": tag_ref(*id)?, "present": present }))
            }).collect::<Vec<_>>()
        })
        .collect();
    let lists: Vec<Value> = u
        .lists
        .iter()
        .map(|l| {
            json!({
                "kind": l.kind, "name": l.name, "notes": l.notes, "folder": l.folder,
                "filter": l.filter,
                "families": u.list_items.get(&l.id).cloned().unwrap_or_default(),
            })
        })
        .collect();
    let classes: Vec<Value> =
        u.class_overrides.iter().map(|(f, c)| json!({ "family": f, "class": c })).collect();
    let licenses: Vec<Value> = u
        .license_overrides
        .iter()
        .map(|(s, v, c)| json!({ "scope": s, "value": v, "class": c }))
        .collect();
    let ratings: Vec<Value> = u.ratings.iter().map(|(f, n)| json!({ "family": f, "stars": n })).collect();
    let doc = json!({
        "typothek": 1,
        "tag_groups": groups,
        "family_tags": family_tags,
        "style_tags": face_tags,
        "lists": lists,
        "class_corrections": classes,
        "license_corrections": licenses,
        "ratings": ratings,
    });
    serde_json::to_string_pretty(&doc).map_err(|e| Error::Other(e.to_string()))
}

#[derive(Debug, Default, PartialEq)]
pub struct ImportSummary {
    pub tags_created: usize,
    pub family_tags: usize,
    pub lists: usize,
    pub list_items: usize,
}

/// Merges an exported document into the database. Nothing is deleted:
/// missing tags and lists are created, existing ones are filled.
pub fn import_json(db: &Db, text: &str) -> Result<ImportSummary> {
    let doc: Value = serde_json::from_str(text).map_err(|e| Error::Other(format!("not valid JSON: {e}")))?;
    if doc["typothek"].as_i64() != Some(1) {
        return Err(Error::Other("this is not a Typothek export".into()));
    }
    let mut sum = ImportSummary::default();
    let tx = db.conn.unchecked_transaction()?;
    let mut tag_ids: HashMap<(String, String), i64> = HashMap::new();
    let mut ensure_tag = |group: &str, tag: &str, sum: &mut ImportSummary| -> rusqlite::Result<i64> {
        if let Some(id) = tag_ids.get(&(group.to_string(), tag.to_string())) {
            return Ok(*id);
        }
        tx.execute(
            "INSERT OR IGNORE INTO tag_groups(name, position)
             VALUES (?1, (SELECT ifnull(max(position), 0) + 1 FROM tag_groups))",
            [group],
        )?;
        let gid: i64 = tx.query_row("SELECT id FROM tag_groups WHERE name = ?1", [group], |r| r.get(0))?;
        let made = tx.execute(
            "INSERT OR IGNORE INTO tags(group_id, name, position)
             VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM tags WHERE group_id = ?1))",
            params![gid, tag],
        )?;
        sum.tags_created += made;
        let id: i64 = tx.query_row(
            "SELECT id FROM tags WHERE group_id = ?1 AND name = ?2",
            params![gid, tag],
            |r| r.get(0),
        )?;
        tag_ids.insert((group.to_string(), tag.to_string()), id);
        Ok(id)
    };
    let empty = Vec::new();
    for g in doc["tag_groups"].as_array().unwrap_or(&empty) {
        let Some(name) = g["name"].as_str() else { continue };
        for t in g["tags"].as_array().unwrap_or(&empty) {
            if let Some(t) = t.as_str() {
                ensure_tag(name, t, &mut sum)?;
            }
        }
    }
    for ft in doc["family_tags"].as_array().unwrap_or(&empty) {
        let Some(fam) = ft["family"].as_str() else { continue };
        for t in ft["tags"].as_array().unwrap_or(&empty) {
            let (Some(g), Some(n)) = (t[0].as_str(), t[1].as_str()) else { continue };
            let id = ensure_tag(g, n, &mut sum)?;
            sum.family_tags += tx.execute(
                "INSERT OR IGNORE INTO family_tags(family_name, tag_id, origin) VALUES (?1, ?2, 'user')",
                params![fam, id],
            )?;
        }
    }
    for st in doc["style_tags"].as_array().unwrap_or(&empty) {
        let (Some(file), Some(face), Some(g), Some(n)) =
            (st["file"].as_str().and_then(unhex), st["face"].as_i64(), st["tag"][0].as_str(), st["tag"][1].as_str())
        else {
            continue;
        };
        let id = ensure_tag(g, n, &mut sum)?;
        tx.execute(
            "INSERT OR REPLACE INTO face_tag_overrides(file_hash, face_index, tag_id, present) VALUES (?1, ?2, ?3, ?4)",
            params![file, face, id, st["present"].as_bool().unwrap_or(true)],
        )?;
    }
    for l in doc["lists"].as_array().unwrap_or(&empty) {
        let (Some(kind), Some(name)) = (l["kind"].as_str(), l["name"].as_str()) else { continue };
        let existing: Option<i64> = tx
            .query_row("SELECT id FROM lists WHERE kind = ?1 AND name = ?2", params![kind, name], |r| r.get(0))
            .optional()?;
        let id = match existing {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO lists(kind, name, position, notes, folder, filter, created_at)
                     VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM lists), ?3, ?4, ?5, ?6)",
                    params![
                        kind,
                        name,
                        l["notes"].as_str().unwrap_or(""),
                        l["folder"].as_str().unwrap_or(""),
                        l["filter"].as_str().unwrap_or(""),
                        now_secs()
                    ],
                )?;
                sum.lists += 1;
                tx.last_insert_rowid()
            }
        };
        for f in l["families"].as_array().unwrap_or(&empty) {
            if let Some(f) = f.as_str() {
                sum.list_items += tx.execute(
                    "INSERT OR IGNORE INTO list_items(list_id, family_name, position, added_at)
                     VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM list_items WHERE list_id = ?1), ?3)",
                    params![id, f, now_secs()],
                )?;
            }
        }
    }
    for c in doc["class_corrections"].as_array().unwrap_or(&empty) {
        if let (Some(f), Some(class)) = (c["family"].as_str(), c["class"].as_i64()) {
            tx.execute("INSERT OR REPLACE INTO family_class(family_name, class) VALUES (?1, ?2)", params![f, class])?;
        }
    }
    for c in doc["ratings"].as_array().unwrap_or(&empty) {
        if let (Some(f), Some(n)) = (c["family"].as_str(), c["stars"].as_i64()) {
            tx.execute(
                "INSERT OR REPLACE INTO ratings(family_name, stars) VALUES (?1, ?2)",
                params![f, n.clamp(1, 5)],
            )?;
        }
    }
    for c in doc["license_corrections"].as_array().unwrap_or(&empty) {
        if let (Some(s), Some(v), Some(class)) = (c["scope"].as_str(), c["value"].as_str(), c["class"].as_str()) {
            tx.execute(
                "INSERT OR REPLACE INTO license_overrides(scope, scope_value, class) VALUES (?1, ?2, ?3)",
                params![s, v, class],
            )?;
        }
    }
    drop(ensure_tag);
    tx.commit()?;
    Ok(sum)
}

/// Families in any list of the given kinds.
pub fn families_in_kinds(u: &UserData, kinds: &[&str]) -> HashSet<String> {
    u.lists
        .iter()
        .filter(|l| kinds.contains(&l.kind.as_str()))
        .flat_map(|l| u.list_items.get(&l.id).cloned().unwrap_or_default())
        .collect()
}

// --- seed tags from Google Fonts' tag data --------------------------------------

/// What `import_google_tags` did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SeedSummary {
    /// Families that got at least one tag.
    pub families: usize,
    /// Family tags added (tags a family already had are not counted).
    pub family_tags: usize,
    pub tags_created: usize,
    /// Rows left out: score too low, or a kind of tag Typothek has no place for.
    pub skipped: usize,
}

/// Where a tag of Google's data goes: group and tag name in Typothek.
/// `None` for kinds that are not taken over (quality scores, special use).
fn google_tag_target(path: &str) -> Option<(&'static str, String)> {
    let mut parts = path.trim_matches('/').splitn(2, '/');
    let (kind, name) = (parts.next()?, parts.next()?.trim());
    let renamed = |n: &str| match n {
        "Woodtype" => "Wood type",
        "Monospace" => "Monospaced",
        "Upright Script" => "Upright",
        "Fat Face" => "Fatface",
        "Humanist Venetian" => "Humanist",
        "Old Style Garalde" => "Old Style",
        "Valentine's Day" => "Valentine's",
        other => other,
    }
    .to_string();
    Some(match kind {
        "Expressive" => ("Feeling", renamed(name)),
        "Theme" | "Monospace" => ("Appearance", renamed(name)),
        "Script" => ("Calligraphy", renamed(name)),
        "Serif" => ("Serif", renamed(name)),
        "Slab" => ("Serif", "Slab".to_string()),
        "Sans" => ("Sans Serif", renamed(name)),
        "Seasonal" => ("Seasonal", renamed(name)),
        _ => return None,
    })
}

/// Splits one CSV line; fields may be quoted and then contain commas.
fn csv_fields(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Tags families from the tag data of the Google Fonts repository
/// (`tags/all/families.csv`: family, position in the design space, tag,
/// score from 0 to 100). A family gets a tag when its best score for it is
/// at least `min_score`. Tags are added with origin `seed`; nothing the user
/// set is changed or removed. Families need not be in the library yet.
pub fn import_google_tags(db: &Db, csv: &str, min_score: f32) -> Result<SeedSummary> {
    let mut summary = SeedSummary::default();
    // Best score per (family, group, tag).
    let mut best: HashMap<(String, &'static str, String), f32> = HashMap::new();
    for line in csv.lines() {
        let f = csv_fields(line);
        let (Some(family), Some(tag), Some(score)) = (f.first(), f.get(2), f.get(3)) else { continue };
        let Ok(score) = score.trim().parse::<f32>() else { continue };
        let Some((group, name)) = google_tag_target(tag) else {
            summary.skipped += 1;
            continue;
        };
        let family = family.trim();
        if family.is_empty() {
            continue;
        }
        let e = best.entry((family.to_string(), group, name)).or_insert(f32::MIN);
        *e = e.max(score);
    }
    let tx = db.conn.unchecked_transaction()?;
    let mut tag_ids: HashMap<(&'static str, String), i64> = HashMap::new();
    let mut tagged: HashSet<String> = HashSet::new();
    let mut rows: Vec<_> = best.into_iter().collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    for ((family, group, name), score) in rows {
        if score < min_score {
            summary.skipped += 1;
            continue;
        }
        // Every serif, sans serif and script family is also in its group's "All".
        let mut names = vec![name];
        if matches!(group, "Serif" | "Sans Serif" | "Calligraphy") {
            names.push("All".to_string());
        }
        for name in names {
            let id = match tag_ids.get(&(group, name.clone())) {
                Some(id) => *id,
                None => {
                    let gid: i64 =
                        tx.query_row("SELECT id FROM tag_groups WHERE name = ?1", [group], |r| r.get(0)).or_else(|_| {
                            tx.execute(
                                "INSERT INTO tag_groups(name, position, shipped)
                                 VALUES (?1, (SELECT ifnull(max(position), 0) + 1 FROM tag_groups), 0)",
                                [group],
                            )
                            .map(|_| tx.last_insert_rowid())
                        })?;
                    let found: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM tags WHERE group_id = ?1 AND name = ?2 COLLATE NOCASE",
                            params![gid, name],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let id = match found {
                        Some(id) => id,
                        None => {
                            tx.execute(
                                "INSERT INTO tags(group_id, name, position)
                                 VALUES (?1, ?2, (SELECT ifnull(max(position), 0) + 1 FROM tags WHERE group_id = ?1))",
                                params![gid, name],
                            )?;
                            summary.tags_created += 1;
                            tx.last_insert_rowid()
                        }
                    };
                    tag_ids.insert((group, name.clone()), id);
                    id
                }
            };
            let added = tx.execute(
                "INSERT OR IGNORE INTO family_tags(family_name, tag_id, origin, weight) VALUES (?1, ?2, 'seed', ?3)",
                params![family, id, score.round() as i64],
            )?;
            summary.family_tags += added;
            if added > 0 {
                tagged.insert(family.clone());
            }
        }
    }
    tx.commit()?;
    summary.families = tagged.len();
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_lists_and_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let u = UserData::load(&db).unwrap();
        assert_eq!(u.groups.len(), SHIPPED_TAGS.len());
        assert!(u.favorites_id().is_some());
        let calm = u.tags.iter().find(|t| t.name == "Calm").unwrap().id;
        let loud = u.tags.iter().find(|t| t.name == "Loud").unwrap().id;

        let fams: Vec<String> = (0..500).map(|i| format!("Family {i}")).collect();
        let refs: Vec<&str> = fams.iter().map(String::as_str).collect();
        set_family_tag(&db, &refs, calm, true).unwrap();
        set_family_tag(&db, &refs[..10], loud, true).unwrap();
        merge_tags(&db, loud, calm).unwrap();
        let project = create_list(&db, "project", "Poster", "").unwrap();
        add_to_list(&db, project, &refs[..3]).unwrap();
        move_in_list(&db, project, "Family 2", -1).unwrap();
        add_to_list(&db, u.favorites_id().unwrap(), &refs[..1]).unwrap();

        let u = UserData::load(&db).unwrap();
        assert_eq!(u.family_tags.len(), 500);
        assert!(u.tags.iter().all(|t| t.id != loud));
        assert_eq!(u.list_items[&project], vec!["Family 0", "Family 2", "Family 1"]);

        let json = export_json(&db).unwrap();
        let other = Db::open_in_memory().unwrap();
        let sum = import_json(&other, &json).unwrap();
        assert_eq!(sum.family_tags, 500);
        assert_eq!(sum.lists, 1);
        let again = import_json(&other, &json).unwrap();
        assert_eq!(again.family_tags, 0, "importing twice adds nothing");
        let o = UserData::load(&other).unwrap();
        assert_eq!(o.family_tags.len(), 500);
        let poster = o.lists.iter().find(|l| l.name == "Poster").unwrap().id;
        assert_eq!(o.list_items[&poster], vec!["Family 0", "Family 2", "Family 1"]);
    }

    #[test]
    fn google_tags_are_seeded() {
        let db = Db::open_in_memory().unwrap();
        let csv = "ABeeZee,,/Expressive/Calm,81\n\
                   ABeeZee,,/Expressive/Loud,3\n\
                   ABeeZee,,/Sans/Geometric,70\n\
                   ABeeZee,,/Quality/Drawing,90\n\
                   Roboto Flex,\"wdth,wght@100,400\",/Expressive/Calm,20\n\
                   Roboto Flex,\"wdth,wght@100,900\",/Expressive/Calm,66\n\
                   Rye,,/Theme/Woodtype,80\n\
                   Rye,,/Expressive/Sincere,55\n\
                   Rye,,/Slab/Clarendon,60\n";
        let s = import_google_tags(&db, csv, 50.0).unwrap();
        // Calm, Geometric + All (ABeeZee), Calm (Roboto Flex), Wood type, Sincere, Slab + All (Rye).
        assert_eq!(s.family_tags, 8);
        assert_eq!(s.families, 3);
        assert_eq!(s.tags_created, 1, "only Sincere is new");
        assert_eq!(s.skipped, 2, "the low score and the quality row");
        let u = UserData::load(&db).unwrap();
        let has = |family: &str, tag: &str| {
            u.tags.iter().filter(|t| t.name == tag).any(|t| u.family_tags.get(family).is_some_and(|ids| ids.contains(&t.id)))
        };
        assert!(has("ABeeZee", "Calm") && has("ABeeZee", "Geometric") && !has("ABeeZee", "Loud"));
        assert!(has("Roboto Flex", "Calm"), "the best score of several positions counts");
        assert!(has("Rye", "Wood type") && has("Rye", "Slab") && has("Rye", "Sincere"));
        // A second run adds nothing.
        let again = import_google_tags(&db, csv, 50.0).unwrap();
        assert_eq!((again.family_tags, again.tags_created), (0, 0));
    }

    #[test]
    fn ratings_are_kept_and_exported() {
        let db = Db::open_in_memory().unwrap();
        set_rating(&db, &["Alpha", "Beta"], Some(1)).unwrap();
        set_rating(&db, &["Beta"], Some(4)).unwrap();
        set_rating(&db, &["Gamma"], Some(9)).unwrap();
        set_rating(&db, &["Alpha"], None).unwrap();
        let u = UserData::load(&db).unwrap();
        assert_eq!(u.ratings.get("Alpha"), None);
        assert_eq!(u.ratings.get("Beta"), Some(&4));
        assert_eq!(u.ratings.get("Gamma"), Some(&5), "more than five stars is five");
        let other = Db::open_in_memory().unwrap();
        import_json(&other, &export_json(&db).unwrap()).unwrap();
        assert_eq!(UserData::load(&other).unwrap().ratings, u.ratings);
    }
}
