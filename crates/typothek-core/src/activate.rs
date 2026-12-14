//! Activating and deactivating fonts for the current user, without admin
//! rights and without moving the font file.
//!
//! * Session mode: `AddFontResourceExW`. The font is gone after sign-out.
//! * Permanent mode: the same, plus a value under
//!   `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts` that points at
//!   the file, which Windows 10 1809 and later load at sign-in.
//!
//! Typothek only ever removes what it activated itself: the `activations`
//! table is the list of what it may touch.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use rusqlite::params;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

use crate::db::Db;
use crate::{now_secs, Error, Result};

const FONTS_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Fonts";
/// Windows discards this key at sign-out, which makes it a session marker.
const VOLATILE_KEY: &str = "Volatile Environment";
const SESSION_VALUE: &str = "TypothekSession";
const LOAD_THREADS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Session,
    Permanent,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Session => "session",
            Mode::Permanent => "permanent",
        }
    }
}

/// One font file to activate.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    pub path: &'a str,
    pub hash: Option<&'a [u8]>,
    /// Name for the registry entry, usually family and style.
    pub name: &'a str,
}

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn add_resource(path: &str) -> bool {
    // SAFETY: a valid NUL-terminated wide string; no flags, no reserved data.
    unsafe { windows_sys::Win32::Graphics::Gdi::AddFontResourceExW(wide(path).as_ptr(), 0, std::ptr::null()) > 0 }
}

fn remove_resource(path: &str) -> bool {
    // SAFETY: as above.
    unsafe { windows_sys::Win32::Graphics::Gdi::RemoveFontResourceExW(wide(path).as_ptr(), 0, std::ptr::null()) != 0 }
}

/// Tells running programs that the set of fonts changed. Posted, not sent:
/// waiting for every window to answer took about half a second per call
/// when measured, and nothing is gained by waiting.
pub fn broadcast() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HWND_BROADCAST, WM_FONTCHANGE};
    // SAFETY: posting a parameterless message to all top-level windows.
    unsafe {
        PostMessageW(HWND_BROADCAST, WM_FONTCHANGE, 0, 0);
    }
}

fn can_activate(path: &str) -> Result<()> {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
        return Err(Error::Other(format!("Windows cannot load .{ext} files as installed fonts")));
    }
    if !Path::new(path).is_file() {
        return Err(Error::Other(format!("the file is not available: {path}")));
    }
    Ok(())
}

/// Registry value name for a font; made unique if another file has it.
fn registry_name(fonts: &RegKey, name: &str, path: &str) -> String {
    let base = format!("{} (TrueType)", name.trim());
    match fonts.get_value::<String, _>(&base) {
        Ok(existing) if !existing.eq_ignore_ascii_case(path) => {
            format!("{} [Typothek {:08x}] (TrueType)", name.trim(), fxhash(path))
        }
        _ => base,
    }
}

fn fxhash(s: &str) -> u32 {
    s.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// Activates the files. Returns how many were activated and the error of
/// each that was not. One broadcast for the whole batch.
pub fn activate(db: &Db, items: &[Item], mode: Mode) -> Result<(usize, Vec<String>)> {
    let fonts = if mode == Mode::Permanent {
        Some(RegKey::predef(HKEY_CURRENT_USER).create_subkey(FONTS_KEY).map_err(Error::Io)?.0)
    } else {
        None
    };
    let mut done = 0;
    let mut errors = Vec::new();
    let tx = db.conn.unchecked_transaction()?;
    // What is already active, and what Windows must load.
    let mut previous_of: Vec<Option<(String, Option<String>)>> = Vec::with_capacity(items.len());
    let mut usable: Vec<bool> = Vec::with_capacity(items.len());
    for item in items {
        let ok = match can_activate(item.path) {
            Ok(()) => true,
            Err(e) => {
                errors.push(e.to_string());
                false
            }
        };
        usable.push(ok);
        previous_of.push(
            tx.query_row("SELECT mode, reg_name FROM activations WHERE path = ?1", [item.path], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .ok(),
        );
    }
    // Loading is done on several threads: one call after another took about
    // 0.3 s each when measured, because Windows settles after every change.
    let to_load: Vec<usize> = (0..items.len()).filter(|i| usable[*i] && previous_of[*i].is_none()).collect();
    let loaded: std::collections::HashSet<usize> = std::thread::scope(|scope| {
        let chunk = to_load.len().div_ceil(LOAD_THREADS).max(1);
        let handles: Vec<_> = to_load
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().copied().filter(|i| add_resource(items[*i].path)).collect::<Vec<_>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    for (i, item) in items.iter().enumerate() {
        if !usable[i] {
            continue;
        }
        let previous = previous_of[i].clone();
        if previous.is_none() && !loaded.contains(&i) {
            errors.push(format!("Windows refused to load {}", item.path));
            continue;
        }
        let mut reg_name = previous.as_ref().and_then(|p| p.1.clone());
        if let Some(fonts) = &fonts {
            if reg_name.is_none() {
                let name = registry_name(fonts, item.name, item.path);
                fonts.set_value(&name, &item.path).map_err(Error::Io)?;
                reg_name = Some(name);
            }
        }
        // Permanent wins over session when a font is activated twice.
        let stored = match (&previous, mode) {
            (Some((m, _)), Mode::Session) if m == "permanent" => "permanent",
            _ => mode.as_str(),
        };
        tx.execute(
            "INSERT INTO activations(path, file_hash, mode, reg_name, activated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET mode = excluded.mode, reg_name = excluded.reg_name",
            params![item.path, item.hash, stored, reg_name, now_secs()],
        )?;
        done += 1;
    }
    tx.commit()?;
    mark_session();
    if done > 0 {
        broadcast();
    }
    Ok((done, errors))
}

/// Deactivates files Typothek activated. Paths it did not activate are left
/// alone, which protects Windows' own fonts.
pub fn deactivate(db: &Db, paths: &[&str]) -> Result<usize> {
    let fonts = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(FONTS_KEY, KEY_READ | KEY_SET_VALUE).ok();
    let mut done = 0;
    let tx = db.conn.unchecked_transaction()?;
    for path in paths {
        let row: Option<Option<String>> = tx
            .query_row("SELECT reg_name FROM activations WHERE path = ?1", [path], |r| r.get(0))
            .ok();
        let Some(reg_name) = row else { continue };
        remove_resource(path);
        if let (Some(fonts), Some(name)) = (&fonts, reg_name) {
            // Only delete the value if it still points at this file.
            if fonts.get_value::<String, _>(&name).is_ok_and(|v| v.eq_ignore_ascii_case(path)) {
                let _ = fonts.delete_value(&name);
            }
        }
        tx.execute("DELETE FROM activations WHERE path = ?1", [path])?;
        done += 1;
    }
    tx.commit()?;
    if done > 0 {
        broadcast();
    }
    Ok(done)
}

pub fn deactivate_all(db: &Db) -> Result<usize> {
    let paths: Vec<String> = db
        .conn
        .prepare("SELECT path FROM activations")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    deactivate(db, &refs)
}

fn mark_session() {
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(VOLATILE_KEY, KEY_SET_VALUE) {
        let _ = key.set_value(SESSION_VALUE, &"1");
    }
}

fn same_session() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(VOLATILE_KEY)
        .and_then(|k| k.get_value::<String, _>(SESSION_VALUE))
        .is_ok()
}

#[derive(Debug, Default, PartialEq)]
pub struct Reconciled {
    /// Session activations forgotten because the user signed out since.
    pub ended_sessions: usize,
    /// Permanent activations whose registry entry was removed outside.
    pub removed_outside: usize,
    /// Active fonts whose file is not there (for example a missing drive).
    /// They stay activated and are reported.
    pub unavailable: Vec<String>,
}

/// Brings the `activations` table in line with Windows at start-up.
pub fn reconcile(db: &Db) -> Result<Reconciled> {
    let mut rec = Reconciled::default();
    let rows: Vec<(String, String, Option<String>)> = db
        .conn
        .prepare("SELECT path, mode, reg_name FROM activations")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let fonts = RegKey::predef(HKEY_CURRENT_USER).open_subkey(FONTS_KEY).ok();
    let new_session = !same_session();
    for (path, mode, reg_name) in rows {
        if mode == "session" {
            if new_session {
                db.conn.execute("DELETE FROM activations WHERE path = ?1", [&path])?;
                rec.ended_sessions += 1;
                continue;
            }
        } else {
            let present = match (&fonts, &reg_name) {
                (Some(f), Some(n)) => f.get_value::<String, _>(n).is_ok_and(|v| v.eq_ignore_ascii_case(&path)),
                _ => false,
            };
            if !present {
                db.conn.execute("DELETE FROM activations WHERE path = ?1", [&path])?;
                rec.removed_outside += 1;
                continue;
            }
        }
        if !Path::new(&path).is_file() {
            rec.unavailable.push(path);
        }
    }
    mark_session();
    Ok(rec)
}

/// Fonts installed for this user, by whoever: registry value name and path.
pub fn user_registry_fonts() -> Vec<(String, String)> {
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(FONTS_KEY) else { return Vec::new() };
    key.enum_values()
        .flatten()
        .map(|(name, value)| (name, value.to_string()))
        .collect()
}

/// Calls `changed` whenever the per-user font list in the registry changes,
/// from any program. Blocks; run it on its own thread. Returns if the key
/// cannot be watched.
pub fn watch_registry(mut changed: impl FnMut() -> bool) {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER as HKCU, KEY_NOTIFY,
        REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME,
    };
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: plain registry calls with valid pointers; the key is closed below.
    unsafe {
        if RegOpenKeyExW(HKCU, wide(FONTS_KEY).as_ptr(), 0, KEY_NOTIFY, &mut key) != 0 {
            return;
        }
        loop {
            // Synchronous: returns when something under the key changes.
            let r = RegNotifyChangeKeyValue(
                key,
                0,
                REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME,
                std::ptr::null_mut(),
                0,
            );
            if r != 0 || !changed() {
                break;
            }
        }
        RegCloseKey(key);
    }
}
