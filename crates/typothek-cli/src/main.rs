//! Command-line front end for the Typothek core: scan, inspect and test the
//! library without the UI.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use typothek_core::db::Db;
use typothek_core::parse;
use typothek_core::scan::{self, ScanOptions, ScanSummary};
use typothek_core::snapshot::Snapshot;
use typothek_core::watch::SourceWatcher;

const USAGE: &str = "\
typothek <command> [options]

Commands:
  scan      Scan all sources into the database (incremental)
  stats     Show what the database holds and time the snapshot load
  failed    List files that could not be read, with the reason
  dupes     List files with identical content
  watch     Scan, then rescan whenever a source folder changes
  fuzz      Feed damaged copies of real fonts to the parser
  activate <file>...     Activate font files (add --permanent to keep them)
  deactivate <file>...   Deactivate font files Typothek activated
  deactivate-all         Deactivate everything Typothek activated
  activated              List what Typothek has activated
  export <file.json>     Write tags, lists and projects to a file
  import <file.json>     Merge an exported file into the library
  seed-tags <families.csv> [--min-score N]
                         Tag families from the Google Fonts tag data
                         (tags/all/families.csv of github.com/google/fonts);
                         a tag is taken from score N up (default 50)
  licenses <labels.csv>  Compare detected licenses with known ones
  budget                 Check scan, snapshot and filter times against the budget

Options:
  --db <file>        Database file (default: %APPDATA%\\Typothek\\typothek.db)
  --dir <folder>     Add a source folder (repeatable; scan and watch)
  --no-defaults      Do not add Windows' font folders as sources
  --threads <n>      Parser threads (default: half the cores, 2 to 8)
  --json <file>      scan: also write the summary as JSON
  --files <n>        fuzz: number of font files to damage (default 200)
  --mutations <n>    fuzz: damaged copies per file (default 50)
  --permanent        activate: keep the fonts after sign-out
  --min-score <n>    seed-tags: lowest score that gives a tag (default 50)
";

struct Args {
    command: String,
    db: PathBuf,
    dirs: Vec<PathBuf>,
    defaults: bool,
    threads: usize,
    json: Option<PathBuf>,
    files: usize,
    mutations: usize,
    permanent: bool,
    min_score: f32,
    rest: Vec<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let command = it.next().ok_or("no command given")?;
    let mut a = Args {
        command,
        db: Db::default_path(),
        dirs: Vec::new(),
        defaults: true,
        threads: 0,
        json: None,
        files: 200,
        mutations: 50,
        permanent: false,
        min_score: 50.0,
        rest: Vec::new(),
    };
    while let Some(flag) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        let number = |s: String, name: &str| {
            s.parse::<usize>().map_err(|_| format!("{name} needs a number"))
        };
        match flag.as_str() {
            "--db" => a.db = PathBuf::from(value("--db")?),
            "--dir" => a.dirs.push(PathBuf::from(value("--dir")?)),
            "--no-defaults" => a.defaults = false,
            "--threads" => a.threads = number(value("--threads")?, "--threads")?,
            "--json" => a.json = Some(PathBuf::from(value("--json")?)),
            "--files" => a.files = number(value("--files")?, "--files")?,
            "--mutations" => a.mutations = number(value("--mutations")?, "--mutations")?,
            "--permanent" => a.permanent = true,
            "--min-score" => {
                a.min_score = value("--min-score")?.parse().map_err(|_| "--min-score needs a number".to_string())?
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other => a.rest.push(other.to_string()),
        }
    }
    Ok(a)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let result = match args.command.as_str() {
        "scan" => cmd_scan(&args),
        "stats" => cmd_stats(&args),
        "failed" => cmd_failed(&args),
        "dupes" => cmd_dupes(&args),
        "watch" => cmd_watch(&args),
        "fuzz" => cmd_fuzz(&args),
        "activate" | "deactivate" | "deactivate-all" | "activated" => cmd_activation(&args),
        "export" | "import" => cmd_transfer(&args),
        "seed-tags" => cmd_seed_tags(&args),
        "licenses" => cmd_licenses(&args),
        "budget" => cmd_budget(&args),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other}\n\n{USAGE}").into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

type CmdResult = Result<(), Box<dyn std::error::Error>>;

fn open(args: &Args) -> Result<Db, Box<dyn std::error::Error>> {
    let db = Db::open(&args.db)?;
    if args.defaults {
        db.ensure_default_sources()?;
    }
    for dir in &args.dirs {
        let dir = std::path::absolute(dir)?;
        db.add_source(&dir, "folder", false)?;
    }
    Ok(db)
}

fn run_scan(db: &mut Db, args: &Args, show_progress: bool) -> Result<ScanSummary, typothek_core::Error> {
    let cancel = AtomicBool::new(false);
    let opts = ScanOptions { threads: args.threads };
    scan::scan(db, &opts, &cancel, &mut |p| {
        if show_progress && p.files_to_parse > 0 {
            eprint!(
                "\r  parsed {} of {} ({} failed)   ",
                p.files_parsed, p.files_to_parse, p.failed
            );
        }
    })
}

fn rate(count: usize, time: Duration) -> f64 {
    if time.as_secs_f64() > 0.0 {
        count as f64 / time.as_secs_f64()
    } else {
        0.0
    }
}

fn print_summary(s: &ScanSummary) {
    println!(
        "found {} font files: {} unchanged, {} new, {} changed, {} removed",
        s.files_found, s.unchanged, s.added, s.changed, s.removed
    );
    if s.parsed() > 0 {
        println!(
            "parsed {} files ({} faces, {} failed) in {:.0} ms = {:.0} files/s",
            s.parsed(),
            s.faces_added,
            s.failed,
            s.parse.as_secs_f64() * 1000.0,
            rate(s.parsed(), s.parse)
        );
    }
    println!(
        "walk {:.0} ms, total {:.0} ms",
        s.walk.as_secs_f64() * 1000.0,
        s.total.as_secs_f64() * 1000.0
    );
    for m in &s.missing_sources {
        println!("source not available, kept in the index: {m}");
    }
}

fn cmd_scan(args: &Args) -> CmdResult {
    let mut db = open(args)?;
    let s = run_scan(&mut db, args, true)?;
    eprintln!();
    print_summary(&s);
    if let Some(path) = &args.json {
        let json = format!(
            "{{\n  \"files_found\": {},\n  \"unchanged\": {},\n  \"added\": {},\n  \"changed\": {},\n  \"removed\": {},\n  \"failed\": {},\n  \"faces_added\": {},\n  \"walk_ms\": {:.1},\n  \"parse_ms\": {:.1},\n  \"total_ms\": {:.1},\n  \"files_per_second\": {:.0}\n}}\n",
            s.files_found,
            s.unchanged,
            s.added,
            s.changed,
            s.removed,
            s.failed,
            s.faces_added,
            s.walk.as_secs_f64() * 1000.0,
            s.parse.as_secs_f64() * 1000.0,
            s.total.as_secs_f64() * 1000.0,
            rate(s.parsed(), s.parse)
        );
        std::fs::write(path, json)?;
    }
    Ok(())
}

fn cmd_stats(args: &Args) -> CmdResult {
    let started = Instant::now();
    let db = Db::open(&args.db)?;
    let opened = started.elapsed();
    let snap = Snapshot::load(&db)?;
    let ready = started.elapsed();
    let s = db.stats()?;
    println!("database: {}", args.db.display());
    println!("sources:            {}", s.sources);
    println!("files:              {} readable, {} failed", s.files_ok, s.files_failed);
    println!("faces:              {}", s.faces);
    println!("families:           {}", s.families);
    println!("variable faces:     {}", s.variable_faces);
    println!("color faces:        {}", s.color_faces);
    println!("monospaced faces:   {}", s.monospace_faces);
    println!(
        "duplicates:         {} sets, {} extra files",
        s.duplicate_groups, s.duplicate_extra_files
    );
    let formats: Vec<String> = s.by_format.iter().map(|(f, n)| format!("{f} {n}")).collect();
    println!("formats:            {}", formats.join(", "));
    println!(
        "snapshot:           {} families, {} faces, {:.1} MB",
        snap.families.len(),
        snap.faces.len(),
        snap.memory_bytes() as f64 / 1_048_576.0
    );
    println!(
        "start-up:           open {:.1} ms, snapshot {:.1} ms, ready after {:.1} ms",
        opened.as_secs_f64() * 1000.0,
        snap.load_time.as_secs_f64() * 1000.0,
        ready.as_secs_f64() * 1000.0
    );
    Ok(())
}

fn cmd_failed(args: &Args) -> CmdResult {
    let db = Db::open(&args.db)?;
    for (path, error) in db.failed_files()? {
        println!("{path}\n    {error}");
    }
    Ok(())
}

fn cmd_dupes(args: &Args) -> CmdResult {
    let db = Db::open(&args.db)?;
    for group in db.duplicates()? {
        println!("{}", group.join("\n    = "));
    }
    Ok(())
}

fn cmd_watch(args: &Args) -> CmdResult {
    let mut db = open(args)?;
    print_summary(&run_scan(&mut db, args, false)?);
    let folders: Vec<PathBuf> = db.sources()?.into_iter().map(|s| s.path).collect();
    let watcher = SourceWatcher::new(&folders)?;
    for f in &watcher.unwatched {
        println!("not watched (missing): {}", f.display());
    }
    println!("watching {} folders; Ctrl+C stops", folders.len() - watcher.unwatched.len());
    loop {
        let Some(batch) = watcher.next_batch(Duration::from_secs(3600), Duration::from_millis(500))
        else {
            continue;
        };
        println!("{} paths changed", batch.len());
        print_summary(&run_scan(&mut db, args, false)?);
    }
}

// --- fuzz -----------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
}

/// Damages a copy of `data` in one of several ways.
fn mutate(data: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut out = data.to_vec();
    match rng.below(6) {
        // Cut the file off.
        0 => out.truncate(rng.below(data.len())),
        // Flip a few bytes anywhere.
        1 => {
            for _ in 0..1 + rng.below(16) {
                let i = rng.below(out.len());
                out[i] ^= 1 << rng.below(8);
            }
        }
        // Overwrite a field in the header and table directory.
        2 => {
            for _ in 0..1 + rng.below(4) {
                let i = rng.below(out.len().min(1024));
                out[i] = rng.next() as u8;
            }
        }
        // Set a 4-byte field to an extreme value.
        3 => {
            let i = rng.below(out.len().saturating_sub(4));
            let v: u32 = [0, 1, 0x7fff_ffff, 0xffff_ffff, 0xffff][rng.below(5)];
            out[i..i + 4].copy_from_slice(&v.to_be_bytes());
        }
        // Zero a block.
        4 => {
            let start = rng.below(out.len());
            let len = rng.below(4096).min(out.len() - start);
            out[start..start + len].fill(0);
        }
        // Random noise over a block.
        _ => {
            let start = rng.below(out.len());
            let len = rng.below(256).min(out.len() - start);
            for b in &mut out[start..start + len] {
                *b = rng.next() as u8;
            }
        }
    }
    out
}

fn collect_fonts(dirs: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = dirs.to_vec();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if scan::is_font_path(&p) {
                // Small files keep the run short and still cover every table.
                if e.metadata().map(|m| m.len() <= 2 * 1024 * 1024).unwrap_or(false) {
                    found.push(p);
                }
            }
        }
    }
    found.sort();
    // Spread the pick over the whole list instead of taking the first names.
    if found.len() > limit && limit > 0 {
        let step = found.len() as f64 / limit as f64;
        found = (0..limit).map(|i| found[(i as f64 * step) as usize].clone()).collect();
    }
    found
}

fn cmd_fuzz(args: &Args) -> CmdResult {
    let dirs = if args.dirs.is_empty() {
        vec![PathBuf::from(r"C:\Windows\Fonts")]
    } else {
        args.dirs.clone()
    };
    let files = collect_fonts(&dirs, args.files);
    if files.is_empty() {
        return Err("no font files found".into());
    }
    // Panics are counted below; their default output would flood the console.
    std::panic::set_hook(Box::new(|_| {}));

    let (ok, rejected, panics) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let slowest = Mutex::new((Duration::ZERO, String::new()));
    let examples: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let threads = if args.threads == 0 { 4 } else { args.threads };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    let started = Instant::now();

    pool.install(|| {
        files.par_iter().enumerate().for_each(|(fi, path)| {
            let Ok(data) = std::fs::read(path) else { return };
            if data.len() < 16 {
                return;
            }
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ ((fi as u64 + 1) << 20));
            for m in 0..args.mutations {
                let damaged = mutate(&data, &mut rng);
                let t = Instant::now();
                let outcome = std::panic::catch_unwind(|| parse::parse_bytes(&damaged));
                let took = t.elapsed();
                match outcome {
                    Ok(Ok(_)) => ok.fetch_add(1, Ordering::Relaxed),
                    Ok(Err(_)) => rejected.fetch_add(1, Ordering::Relaxed),
                    Err(p) => {
                        let msg = p
                            .downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| p.downcast_ref::<String>().cloned())
                            .unwrap_or_default();
                        let mut ex = examples.lock().unwrap();
                        if ex.len() < 10 {
                            ex.push(format!("{} (copy {m}): {msg}", path.display()));
                        }
                        panics.fetch_add(1, Ordering::Relaxed)
                    }
                };
                let mut s = slowest.lock().unwrap();
                if took > s.0 {
                    *s = (took, format!("{} (copy {m})", path.display()));
                }
            }
        });
    });

    let (ok, rejected, panics) = (
        ok.load(Ordering::Relaxed),
        rejected.load(Ordering::Relaxed),
        panics.load(Ordering::Relaxed),
    );
    println!(
        "{} files x {} damaged copies = {} cases in {:.1} s",
        files.len(),
        args.mutations,
        ok + rejected + panics,
        started.elapsed().as_secs_f64()
    );
    println!("still parsed: {ok}   rejected with an error: {rejected}   panics: {panics}");
    let s = slowest.lock().unwrap();
    println!("slowest case: {:.1} ms, {}", s.0.as_secs_f64() * 1000.0, s.1);
    for e in examples.lock().unwrap().iter() {
        println!("panic: {e}");
    }
    if panics > 0 {
        return Err(format!("{panics} cases made the parser panic (the scan guards against this)").into());
    }
    Ok(())
}


// --- activation ---------------------------------------------------------------

fn cmd_activation(args: &Args) -> CmdResult {
    use typothek_core::activate::{self, Item, Mode};
    let db = Db::open(&args.db)?;
    let paths: Vec<String> = args
        .rest
        .iter()
        .map(|p| std::path::absolute(p).map(|p| p.to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    let started = Instant::now();
    match args.command.as_str() {
        "activate" => {
            let names: Vec<String> = paths
                .iter()
                .map(|p| std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().into_owned())
                .collect();
            let items: Vec<Item> =
                paths.iter().zip(&names).map(|(p, n)| Item { path: p, hash: None, name: n }).collect();
            let mode = if args.permanent { Mode::Permanent } else { Mode::Session };
            let (done, errors) = activate::activate(&db, &items, mode)?;
            println!("activated {done} of {} files ({}) in {:.1} ms", items.len(), mode.as_str(), started.elapsed().as_secs_f64() * 1000.0);
            for e in errors {
                println!("  {e}");
            }
        }
        "deactivate" => {
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            let done = activate::deactivate(&db, &refs)?;
            println!("deactivated {done} of {} files in {:.1} ms", refs.len(), started.elapsed().as_secs_f64() * 1000.0);
        }
        "deactivate-all" => {
            println!("deactivated {} files", activate::deactivate_all(&db)?);
        }
        _ => {
            let rec = activate::reconcile(&db)?;
            let user = typothek_core::user::UserData::load(&db)?;
            let mut rows: Vec<_> = user.activations.iter().collect();
            rows.sort();
            for (path, mode) in &rows {
                println!("{mode:9}  {path}");
            }
            println!("{} files activated by Typothek; {} entries in the user's font registry in all", rows.len(), activate::user_registry_fonts().len());
            for p in rec.unavailable {
                println!("not available: {p}");
            }
        }
    }
    Ok(())
}

fn cmd_transfer(args: &Args) -> CmdResult {
    let db = Db::open(&args.db)?;
    let file = args.rest.first().ok_or("give a file name")?;
    if args.command == "export" {
        std::fs::write(file, typothek_core::user::export_json(&db)?)?;
        println!("exported to {file}");
    } else {
        let s = typothek_core::user::import_json(&db, &std::fs::read_to_string(file)?)?;
        println!("{} new tags, {} family tags, {} lists, {} list entries", s.tags_created, s.family_tags, s.lists, s.list_items);
    }
    Ok(())
}

fn cmd_seed_tags(args: &Args) -> CmdResult {
    let db = Db::open(&args.db)?;
    let file = args.rest.first().ok_or("give the path of families.csv")?;
    let min = args.min_score;
    let s = typothek_core::user::import_google_tags(&db, &std::fs::read_to_string(file)?, min)?;
    println!(
        "{} family tags added to {} families, {} new tags, {} rows left out (score below {min} or not a tag Typothek uses)",
        s.family_tags, s.families, s.tags_created, s.skipped
    );
    Ok(())
}

// --- license accuracy -------------------------------------------------------------

/// Compares the detected license of each family with a label file:
/// one `family,class` per line, `#` starts a comment.
fn cmd_licenses(args: &Args) -> CmdResult {
    use typothek_core::license::CLASSES;
    let db = Db::open(&args.db)?;
    let file = args.rest.first().ok_or("give the label file")?;
    let snap = Snapshot::load(&db)?;
    let mut by_name = std::collections::HashMap::new();
    for f in &snap.families {
        by_name.insert(f.name.to_lowercase(), f);
    }
    let (mut total, mut right, mut unknown, mut missing) = (0, 0, 0, 0);
    let mut wrong = Vec::new();
    for line in std::fs::read_to_string(file)?.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((family, expected)) = line.rsplit_once(',') else { continue };
        let Some(fam) = by_name.get(&family.trim().to_lowercase()) else {
            missing += 1;
            continue;
        };
        total += 1;
        // The family counts as right if any of its files has the expected class.
        let found: std::collections::BTreeSet<&str> =
            snap.faces[fam.faces.clone()].iter().map(|f| CLASSES[f.license as usize].0).collect();
        if found.contains(expected.trim()) {
            right += 1;
        } else if found.iter().all(|c| *c == "unknown") {
            unknown += 1;
        } else {
            wrong.push(format!("{}: expected {}, detected {:?}", family.trim(), expected.trim(), found));
        }
    }
    println!("labelled families in the library: {total} ({missing} labels have no font here)");
    if total > 0 {
        println!("correct:  {right} ({:.0}%)", right as f64 * 100.0 / total as f64);
        println!("unknown:  {unknown} ({:.0}%)", unknown as f64 * 100.0 / total as f64);
        println!("wrong:    {} ({:.0}%)", wrong.len(), wrong.len() as f64 * 100.0 / total as f64);
    }
    for w in wrong {
        println!("  {w}");
    }
    Ok(())
}

// --- budget gate ----------------------------------------------------------------------

/// Scans the sources into a fresh database and checks the times against PRD
/// section 4. Exits with an error if a budget line is missed.
fn cmd_budget(args: &Args) -> CmdResult {
    use typothek_core::index::{Filter, Index, Sort};
    use typothek_core::user::UserData;
    let dir = std::env::temp_dir().join(format!("typothek-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let budget_db = Args { db: dir.join("budget.db"), ..clone_args(args) };
    let mut failures = Vec::new();
    {
        let mut db = open(&budget_db)?;
        let first = run_scan(&mut db, &budget_db, false)?;
        let rate = rate(first.parsed(), first.parse);
        println!("first scan:        {} files, {:.0} files/s (budget 500)", first.parsed(), rate);
        // A small library finishes before the rate means anything.
        if first.parsed() >= 500 && rate < 500.0 {
            failures.push(format!("first scan {rate:.0} files/s"));
        }
        let again = run_scan(&mut db, &budget_db, false)?;
        println!("unchanged rescan:  {:.0} ms (budget 2000)", again.total.as_secs_f64() * 1000.0);
        if again.total.as_millis() > 2000 {
            failures.push("unchanged rescan".into());
        }
    }
    let started = Instant::now();
    let db = Db::open(&budget_db.db)?;
    let snap = Snapshot::load(&db)?;
    let user = UserData::load(&db)?;
    let sources: Vec<(i64, String, String)> =
        db.sources()?.into_iter().map(|s| (s.id, s.path.to_string_lossy().into_owned(), s.kind)).collect();
    let index = Index::build(&snap, &user, &sources);
    let ready = started.elapsed();
    println!("open, snapshot, index: {:.1} ms (part of the 1000 ms start budget; here limited to 300)", ready.as_secs_f64() * 1000.0);
    if ready.as_millis() > 300 {
        failures.push("library load".into());
    }
    let mut filter = Filter::default();
    if let Some(o) = index.option("script", "Latin") {
        filter.set(o, true);
    }
    let t = Instant::now();
    let out = index.apply(&filter, Sort::Name, &snap);
    let facet = t.elapsed();
    filter.text = "sans".into();
    let t = Instant::now();
    index.apply(&filter, Sort::Name, &snap);
    let search = t.elapsed();
    println!("facet change:      {:.2} ms over {} families (budget 16)", facet.as_secs_f64() * 1000.0, out.families.len());
    println!("text search:       {:.2} ms (budget 30)", search.as_secs_f64() * 1000.0);
    if facet.as_millis() > 16 {
        failures.push("facet change".into());
    }
    if search.as_millis() > 30 {
        failures.push("text search".into());
    }
    // Tagging 500 families in one action: write, reload user data, rebuild
    // the index and filter again, as the window does.
    let names: Vec<String> = snap.families.iter().take(500).map(|f| f.name.to_string()).collect();
    if let Some(tag) = user.tags.first().map(|t| t.id) {
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let t = Instant::now();
        typothek_core::user::set_family_tag(&db, &refs, tag, true)?;
        let written = t.elapsed();
        let user = UserData::load(&db)?;
        let index = Index::build(&snap, &user, &sources);
        index.apply(&Filter::default(), Sort::Name, &snap);
        let all = t.elapsed();
        println!(
            "tag {} families:  {:.1} ms to write, {:.1} ms until the list is filtered again (budget 16)",
            names.len(),
            written.as_secs_f64() * 1000.0,
            all.as_secs_f64() * 1000.0
        );
        if names.len() >= 500 && all.as_millis() > 16 {
            failures.push("tagging 500 families".into());
        }
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
    if failures.is_empty() {
        println!("all checked budget lines hold");
        Ok(())
    } else {
        Err(format!("over budget: {}", failures.join(", ")).into())
    }
}

fn clone_args(a: &Args) -> Args {
    Args {
        command: a.command.clone(),
        db: a.db.clone(),
        dirs: a.dirs.clone(),
        defaults: a.defaults,
        threads: a.threads,
        json: a.json.clone(),
        files: a.files,
        mutations: a.mutations,
        permanent: a.permanent,
        min_score: a.min_score,
        rest: a.rest.clone(),
    }
}
