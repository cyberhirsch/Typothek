//! Scans the sources into the database.
//!
//! A scan walks every source folder, skips files whose path, size and
//! modified time are unchanged, parses the rest on a thread pool and writes
//! the results from the calling thread. Run it on a background thread; the
//! progress callback and the cancel flag are the only contact with the UI.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use memmap2::Mmap;
use rayon::prelude::*;
use rusqlite::{params, Connection};
use walkdir::WalkDir;

use crate::db::{path_text, Db};
use crate::parse::{parse_guarded, FileMeta};
use crate::{now_secs, Error, Result};

pub const FONT_EXTENSIONS: [&str; 6] = ["ttf", "otf", "ttc", "otc", "woff", "woff2"];

pub fn is_font_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| FONT_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Parser threads. 0 picks half the cores, between 2 and 8.
    pub threads: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions { threads: 0 }
    }
}

pub fn default_threads() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    (cores / 2).clamp(2, 8)
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub files_found: usize,
    pub files_to_parse: usize,
    pub files_parsed: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ScanSummary {
    pub files_found: usize,
    pub unchanged: usize,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    /// Parsed in this scan and not readable as a font.
    pub failed: usize,
    pub faces_added: usize,
    /// Source folders that do not exist right now (for example a drive that
    /// is not connected). Their fonts stay in the index.
    pub missing_sources: Vec<String>,
    pub walk: Duration,
    pub parse: Duration,
    pub total: Duration,
    pub cancelled: bool,
}

impl ScanSummary {
    pub fn parsed(&self) -> usize {
        self.added + self.changed
    }
}

struct Job {
    source_id: i64,
    source_kind: String,
    path: String,
    size: i64,
    mtime: i64,
    /// Row to replace when the file changed.
    old_id: Option<i64>,
}

struct Parsed {
    job_index: usize,
    hash: Option<[u8; 32]>,
    license: crate::license::Verdict,
    outcome: std::result::Result<FileMeta, String>,
}

pub fn scan(
    db: &mut Db,
    opts: &ScanOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ScanSummary> {
    let started = Instant::now();
    let mut summary = ScanSummary::default();
    let mut jobs: Vec<Job> = Vec::new();
    let mut removed_ids: Vec<i64> = Vec::new();
    let mut scanned_sources: Vec<i64> = Vec::new();

    for source in db.sources()? {
        if !source.enabled {
            continue;
        }
        if !source.path.is_dir() {
            summary.missing_sources.push(path_text(&source.path));
            continue;
        }
        let mut known = db.known_files(source.id)?;
        for entry in WalkDir::new(&source.path).into_iter().filter_map(|e| e.ok()) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if !entry.file_type().is_file() || !is_font_path(entry.path()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let size = meta.len() as i64;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            let path = path_text(entry.path());
            summary.files_found += 1;
            match known.remove(&path) {
                Some(k) if k.size == size && k.mtime == mtime => summary.unchanged += 1,
                Some(k) => {
                    summary.changed += 1;
                    jobs.push(Job { source_id: source.id, source_kind: source.kind.clone(), path, size, mtime, old_id: Some(k.id) });
                }
                None => {
                    summary.added += 1;
                    jobs.push(Job { source_id: source.id, source_kind: source.kind.clone(), path, size, mtime, old_id: None });
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // Whatever is left in `known` is no longer on disk.
        removed_ids.extend(known.values().map(|k| k.id));
        scanned_sources.push(source.id);
    }
    summary.walk = started.elapsed();

    let mut prog = Progress {
        files_found: summary.files_found,
        files_to_parse: jobs.len(),
        ..Default::default()
    };
    progress(&prog);

    if cancel.load(Ordering::Relaxed) {
        summary.cancelled = true;
        summary.total = started.elapsed();
        return Ok(summary);
    }

    if !removed_ids.is_empty() {
        let tx = db.conn.transaction()?;
        {
            let mut st = tx.prepare("DELETE FROM files WHERE id = ?1")?;
            for id in &removed_ids {
                st.execute([id])?;
            }
        }
        tx.commit()?;
        summary.removed = removed_ids.len();
    }

    let parse_started = Instant::now();
    if !jobs.is_empty() {
        let threads = if opts.threads == 0 { default_threads() } else { opts.threads };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("typothek-scan-{i}"))
            .build()
            .map_err(|e| Error::Other(format!("cannot start scan threads: {e}")))?;
        // Bounded, so parsed results cannot pile up in memory.
        let (tx, rx) = mpsc::sync_channel::<Parsed>(256);
        let jobs_ref = &jobs;
        let sidecars = crate::license::SidecarCache::default();
        let sidecars_ref = &sidecars;
        let conn = &mut db.conn;

        let written: Result<()> = std::thread::scope(|scope| {
            scope.spawn(move || {
                pool.install(|| {
                    jobs_ref.par_iter().enumerate().for_each_with(tx, |tx, (i, job)| {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let _ = tx.send(process(i, job, sidecars_ref));
                    });
                });
            });

            let mut last_report = Instant::now();
            let mut done = false;
            while !done {
                // One transaction per batch: the UI sees fonts arrive while
                // the scan runs, and a crash loses at most one batch.
                let batch = conn.transaction()?;
                for _ in 0..500 {
                    let Ok(parsed) = rx.recv() else {
                        done = true;
                        break;
                    };
                    let job = &jobs_ref[parsed.job_index];
                    match &parsed.outcome {
                        Ok(meta) => summary.faces_added += meta.faces.len(),
                        Err(_) => {
                            summary.failed += 1;
                            prog.failed += 1;
                        }
                    }
                    write_file(&batch, job, &parsed)?;
                    prog.files_parsed += 1;
                    if last_report.elapsed() >= Duration::from_millis(100) {
                        last_report = Instant::now();
                        progress(&prog);
                    }
                }
                batch.commit()?;
            }
            Ok(())
        });
        written?;
        progress(&prog);
    }
    summary.parse = parse_started.elapsed();
    summary.cancelled = cancel.load(Ordering::Relaxed);

    if !summary.cancelled {
        let now = now_secs();
        for id in scanned_sources {
            db.conn.execute(
                "UPDATE sources SET last_scan_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
        }
    }
    summary.total = started.elapsed();
    Ok(summary)
}

fn process(job_index: usize, job: &Job, sidecars: &crate::license::SidecarCache) -> Parsed {
    let fail = |msg: String| Parsed {
        job_index,
        hash: None,
        license: Default::default(),
        outcome: Err(msg),
    };
    let file = match std::fs::File::open(&job.path) {
        Ok(f) => f,
        Err(e) => return fail(format!("cannot open: {e}")),
    };
    if job.size == 0 {
        return fail("file is empty".into());
    }
    // SAFETY: the map is read-only. If another program truncates the file
    // while it is mapped, the read faults; Typothek never writes font files.
    let map = match unsafe { Mmap::map(&file) } {
        Ok(m) => m,
        Err(e) => return fail(format!("cannot read: {e}")),
    };
    let hash = *blake3::hash(&map).as_bytes();
    let outcome = parse_guarded(&map);
    let license = match &outcome {
        Ok(meta) => crate::license::classify(meta, Path::new(&job.path), &job.source_kind, sidecars),
        Err(_) => Default::default(),
    };
    Parsed { job_index, hash: Some(hash), license, outcome }
}

fn write_file(conn: &Connection, job: &Job, parsed: &Parsed) -> rusqlite::Result<()> {
    if let Some(old) = job.old_id {
        conn.prepare_cached("DELETE FROM files WHERE id = ?1")?
            .execute([old])?;
    }
    let (format, status, error) = match &parsed.outcome {
        Ok(meta) => (Some(meta.format.as_str()), "ok", None),
        Err(e) => (None, "error", Some(e.as_str())),
    };
    conn.prepare_cached(
        "INSERT OR IGNORE INTO first_seen(path, at) VALUES (?1, ?2)",
    )?
    .execute(params![job.path, now_secs()])?;
    conn.prepare_cached(
        "INSERT INTO files(source_id, path, size, mtime, hash, format, status, error, scanned_at,
                           added_at, license_class, license_origin, license_conf)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                 (SELECT at FROM first_seen WHERE path = ?2), ?10, ?11, ?12)",
    )?
    .execute(params![
        job.source_id,
        job.path,
        job.size,
        job.mtime,
        parsed.hash.as_ref().map(|h| &h[..]),
        format,
        status,
        error,
        now_secs(),
        parsed.license.class,
        parsed.license.origin,
        parsed.license.confidence as f64
    ])?;
    let file_id = conn.last_insert_rowid();

    let Ok(meta) = &parsed.outcome else { return Ok(()) };
    for face in &meta.faces {
        // A font without a family name is filed under its file name.
        let fallback;
        let family = if face.family.is_empty() {
            fallback = Path::new(&job.path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Unnamed".into());
            fallback.as_str()
        } else {
            face.family.as_str()
        };
        let family_id = Db::family_id(conn, family)?;
        conn.prepare_cached(
            "INSERT INTO faces(file_id, face_index, family_id, style, full_name, postscript_name,
                weight, width, slant, monospace, panose, family_class, fs_type, vendor,
                units_per_em, x_height, cap_height, glyph_count, color_flags, axes,
                instance_count, features, coverage, codepoint_count, designer, manufacturer,
                version, copyright, license_text, license_url, scripts, langs, class, instances)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33,
                ?34)",
        )?
        .execute(params![
            file_id,
            face.index,
            family_id,
            face.style,
            face.full_name,
            face.postscript_name,
            face.weight,
            face.width as f64,
            face.slant,
            face.monospace,
            &face.panose[..],
            face.family_class,
            face.fs_type,
            face.vendor,
            face.units_per_em,
            face.x_height,
            face.cap_height,
            face.glyph_count,
            face.color_flags,
            face.axes_text(),
            face.instance_count,
            face.features.join(" "),
            face.coverage_blob(),
            face.codepoint_count,
            face.designer,
            face.manufacturer,
            face.version,
            face.copyright,
            face.license_text,
            face.license_url,
            face.scripts as i64,
            face.langs as i64,
            face.class,
            face.instances_text(),
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(db: &mut Db) -> ScanSummary {
        scan(db, &ScanOptions { threads: 2 }, &AtomicBool::new(false), &mut |_| {}).unwrap()
    }

    #[test]
    fn scan_rescan_change_and_remove() {
        let arial = Path::new(r"C:\Windows\Fonts\arial.ttf");
        let collection = Path::new(r"C:\Windows\Fonts\cambria.ttc");
        if !arial.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::copy(arial, dir.path().join("a.ttf")).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::copy(arial, dir.path().join("sub").join("copy.TTF")).unwrap();
        fs::write(dir.path().join("broken.otf"), b"this is not a font file").unwrap();
        fs::write(dir.path().join("empty.ttf"), b"").unwrap();
        fs::write(dir.path().join("notes.txt"), b"ignored").unwrap();
        let has_collection = collection.exists();
        if has_collection {
            fs::copy(collection, dir.path().join("c.ttc")).unwrap();
        }

        let mut db = Db::open_in_memory().unwrap();
        db.add_source(dir.path(), "folder", false).unwrap();
        db.add_source(Path::new(r"Q:\does\not\exist"), "folder", false).unwrap();

        let first = run(&mut db);
        let files = if has_collection { 5 } else { 4 };
        assert_eq!(first.files_found, files);
        assert_eq!(first.added, files);
        assert_eq!(first.failed, 2);
        assert_eq!(first.missing_sources.len(), 1);

        let stats = db.stats().unwrap();
        assert_eq!(stats.files_failed, 2);
        assert_eq!(stats.duplicate_groups, 1);
        assert_eq!(stats.duplicate_extra_files, 1);
        if has_collection {
            assert!(stats.faces >= 4, "collection yields several faces");
        }
        assert_eq!(db.failed_files().unwrap().len(), 2);
        assert_eq!(db.duplicates().unwrap()[0].len(), 2);

        let second = run(&mut db);
        assert_eq!(second.unchanged, files);
        assert_eq!(second.parsed(), 0);

        // A changed file is parsed again; a deleted one leaves the index.
        fs::copy(arial, dir.path().join("broken.otf")).unwrap();
        fs::remove_file(dir.path().join("sub").join("copy.TTF")).unwrap();
        let third = run(&mut db);
        assert_eq!(third.changed, 1);
        assert_eq!(third.removed, 1);
        assert_eq!(third.failed, 0);
        assert_eq!(db.stats().unwrap().files_failed, 1);

        let snap = crate::snapshot::Snapshot::load(&db).unwrap();
        assert!(snap.families.iter().any(|f| &*f.name == "Arial"));
        let arial_family = snap.families.iter().find(|f| &*f.name == "Arial").unwrap();
        let faces = &snap.faces[arial_family.faces.clone()];
        assert_eq!(faces.len(), 2);
        assert_eq!(faces.iter().filter(|f| f.is_duplicate()).count(), 1);
    }
}
