//! The scanner against deliberately broken font files. The set is built at
//! test time from a font on this machine, so no font file has to live in
//! the repository.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use typothek_core::db::Db;
use typothek_core::scan::{scan, ScanOptions};

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

/// Name, bytes, and whether the file must be rejected (true) or may parse.
fn broken_set(good: &[u8]) -> Vec<(&'static str, Vec<u8>, bool)> {
    let mut set: Vec<(&'static str, Vec<u8>, bool)> = Vec::new();
    set.push(("empty.ttf", Vec::new(), true));
    set.push(("three-bytes.ttf", vec![0, 1, 0], true));
    set.push(("text.otf", b"This is a text file with a font's file name.".to_vec(), true));
    set.push(("zeros.ttf", vec![0u8; 1 << 20], true));
    set.push(("header-only.ttf", good[..12].to_vec(), true));
    set.push(("directory-cut.ttf", good[..40].to_vec(), true));
    set.push(("half.ttf", good[..good.len() / 2].to_vec(), false));
    set.push(("last-byte-missing.ttf", good[..good.len() - 1].to_vec(), false));

    // The table directory claims far more tables than the file holds.
    let mut many = good.to_vec();
    many[4] = 0xFF;
    many[5] = 0xFF;
    set.push(("too-many-tables.ttf", many, false));

    // Every table offset points past the end of the file.
    let mut far = good.to_vec();
    let tables = u16::from_be_bytes([good[4], good[5]]) as usize;
    for t in 0..tables {
        let at = 12 + t * 16 + 8;
        far[at..at + 4].copy_from_slice(&be32(0xFFFF_FF00));
    }
    set.push(("offsets-past-end.ttf", far, true));

    // Every table claims to be 4 GB long.
    let mut long = good.to_vec();
    for t in 0..tables {
        let at = 12 + t * 16 + 12;
        long[at..at + 4].copy_from_slice(&be32(0xFFFF_FFFF));
    }
    set.push(("lengths-4gb.ttf", long, true));

    // A collection header that claims four billion fonts.
    let mut ttc = b"ttcf".to_vec();
    ttc.extend_from_slice(&[0, 1, 0, 0]);
    ttc.extend_from_slice(&be32(0xFFFF_FFFF));
    ttc.extend_from_slice(&[0u8; 64]);
    set.push(("four-billion-faces.ttc", ttc, true));

    // Web font headers with nonsense behind them.
    let mut woff2 = b"wOF2".to_vec();
    woff2.extend_from_slice(&[0, 1, 0, 0]);
    woff2.extend_from_slice(&be32(64));
    woff2.extend_from_slice(&[0, 20, 0, 0]);
    woff2.extend_from_slice(&be32(100_000));
    woff2.extend_from_slice(&[0xAB; 44]);
    set.push(("garbage.woff2", woff2.clone(), true));
    woff2[16..20].copy_from_slice(&be32(0xFFFF_FFFF));
    set.push(("claims-4gb.woff2", woff2, true));
    let mut woff = b"wOFF".to_vec();
    woff.extend_from_slice(&[0, 1, 0, 0]);
    woff.extend_from_slice(&be32(44));
    woff.extend_from_slice(&[0xFF, 0xFF, 0, 0]);
    woff.extend_from_slice(&be32(1000));
    woff.extend_from_slice(&[0u8; 24]);
    set.push(("garbage.woff", woff, true));

    // Noise over the name and cmap area.
    let mut noisy = good.to_vec();
    let mut x = 0x1234_5678u32;
    for b in noisy.iter_mut().skip(200).take(60_000) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    set.push(("noise.ttf", noisy, false));
    set
}

#[test]
fn scanner_survives_the_broken_set() {
    let source = Path::new(r"C:\Windows\Fonts\arial.ttf");
    let Ok(good) = fs::read(source) else { return };
    let dir = tempfile::tempdir().unwrap();
    let set = broken_set(&good);
    for (name, bytes, _) in &set {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    fs::write(dir.path().join("good.ttf"), &good).unwrap();

    let mut db = Db::open_in_memory().unwrap();
    db.add_source(dir.path(), "folder", false).unwrap();
    let summary = scan(&mut db, &ScanOptions { threads: 2 }, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(summary.files_found, set.len() + 1, "every file is seen");

    let failed = db.failed_files().unwrap();
    for (name, _, must_fail) in &set {
        let entry = failed.iter().find(|(path, _)| path.ends_with(name));
        if *must_fail {
            let (_, reason) = entry.unwrap_or_else(|| panic!("{name} should be rejected"));
            assert!(!reason.is_empty(), "{name} has a reason");
            assert!(!reason.contains("panicked"), "{name} made the parser panic: {reason}");
        } else if let Some((_, reason)) = entry {
            assert!(!reason.contains("panicked"), "{name} made the parser panic: {reason}");
        }
    }
    assert!(!failed.iter().any(|(path, _)| path.ends_with("good.ttf")));
    // The good font is in the library despite its neighbours.
    assert!(db.stats().unwrap().faces >= 1);
}
