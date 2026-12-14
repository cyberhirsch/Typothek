//! Small cached previews of every font in the default text, kept in memory
//! and in one file beside the database. A row whose real preview is not
//! rendered yet shows its thumbnail, scaled up, so a fast fling never shows
//! an empty row. The file can be deleted at any time; it rebuilds itself.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use eframe::egui;
use typothek_core::snapshot::Snapshot;

/// Font size of a thumbnail, in pixels.
pub const THUMB_PX: u16 = 14;
const MAX_W: usize = 300;
const MAGIC: &[u8; 5] = b"TYTH1";

type FaceKey = ([u8; 32], u32);

enum Msg {
    Thumb(FaceKey, Box<[u8]>),
    Finished,
}

pub struct Thumbs {
    path: PathBuf,
    /// Hash of the text the thumbnails show.
    text_hash: u64,
    /// Per face: width and height (u16 each), then the deflated alpha map.
    map: HashMap<FaceKey, Box<[u8]>>,
    rx: Option<mpsc::Receiver<Msg>>,
    running: Arc<AtomicBool>,
    added: usize,
}

fn hash_text(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn pack(w: usize, h: usize, alpha: &[u8]) -> Box<[u8]> {
    let mut out = Vec::with_capacity(alpha.len() / 3 + 8);
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    let mut enc = flate2::write::DeflateEncoder::new(out, flate2::Compression::fast());
    let _ = enc.write_all(alpha);
    enc.finish().unwrap_or_default().into_boxed_slice()
}

fn unpack(data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let w = u16::from_le_bytes([*data.first()?, *data.get(1)?]) as usize;
    let h = u16::from_le_bytes([*data.get(2)?, *data.get(3)?]) as usize;
    let mut alpha = Vec::with_capacity(w * h);
    flate2::read::DeflateDecoder::new(&data[4..]).take((w * h) as u64 + 1).read_to_end(&mut alpha).ok()?;
    (alpha.len() == w * h && w > 0 && h > 0).then_some((w, h, alpha))
}

impl Thumbs {
    /// Reads the thumbnail file if it was made for the same text.
    pub fn load(path: &Path, text: &str) -> Thumbs {
        let mut t = Thumbs {
            path: path.to_path_buf(),
            text_hash: hash_text(text),
            map: HashMap::new(),
            rx: None,
            running: Arc::new(AtomicBool::new(false)),
            added: 0,
        };
        let Ok(bytes) = std::fs::read(path) else { return t };
        let mut at = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let s = bytes.get(at..at + n)?;
            at += n;
            Some(s)
        };
        if take(5) != Some(MAGIC.as_slice()) {
            return t;
        }
        let stored = take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
        if stored != Some(t.text_hash) {
            return t;
        }
        loop {
            let Some(hash) = take(32).and_then(|h| <[u8; 32]>::try_from(h).ok()) else { break };
            let Some(index) = take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default())) else { break };
            let Some(len) = take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()) as usize) else { break };
            let Some(data) = take(len) else { break };
            t.map.insert((hash, index), data.into());
        }
        t
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn bytes(&self) -> usize {
        self.map.values().map(|v| v.len() + 48).sum()
    }

    /// The thumbnail of a face: width, height, alpha map.
    pub fn get(&self, hash: &[u8; 32], face_index: u32) -> Option<(usize, usize, Vec<u8>)> {
        unpack(self.map.get(&(*hash, face_index))?)
    }

    /// Renders the thumbnails that are missing, on a background thread.
    pub fn generate(&mut self, snap: Arc<Snapshot>, text: &str, ctx: egui::Context) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        if hash_text(text) != self.text_hash {
            self.text_hash = hash_text(text);
            self.map.clear();
        }
        let todo: Vec<(FaceKey, String, u32)> = snap
            .faces
            .iter()
            .filter(|f| !f.is_duplicate())
            .filter_map(|f| {
                let key = (*snap.hash(f)?, f.face_index);
                (!self.map.contains_key(&key)).then(|| (key, snap.path(f).to_string(), f.face_index))
            })
            .collect();
        if todo.is_empty() {
            self.running.store(false, Ordering::SeqCst);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let text = text.to_string();
        let running = self.running.clone();
        let _ = std::thread::Builder::new().name("typothek-thumbs".into()).spawn(move || {
            for (key, path, index) in todo {
                let Some((w, h, alpha)) = crate::preview::render_alpha(&path, index, &text, THUMB_PX) else { continue };
                // Keep the left part of long lines.
                let cw = w.min(MAX_W);
                let cropped: Vec<u8> = (0..h).flat_map(|y| alpha[y * w..y * w + cw].iter().copied()).collect();
                if tx.send(Msg::Thumb(key, pack(cw, h, &cropped))).is_err() {
                    break;
                }
            }
            let _ = tx.send(Msg::Finished);
            running.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// Takes finished thumbnails from the background thread; saves the file
    /// when a run ends.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let mut finished = false;
        // A bounded number per frame keeps the frame short.
        for _ in 0..400 {
            match rx.try_recv() {
                Ok(Msg::Thumb(key, data)) => {
                    self.map.insert(key, data);
                    self.added += 1;
                }
                Ok(Msg::Finished) | Err(mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if finished {
            self.rx = None;
            if self.added > 0 {
                self.added = 0;
                self.save();
            }
        }
    }

    fn save(&self) {
        let mut out = Vec::with_capacity(self.bytes() + 16);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.text_hash.to_le_bytes());
        for ((hash, index), data) in &self.map {
            out.extend_from_slice(hash);
            out.extend_from_slice(&index.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        let path = self.path.clone();
        // Written to a temporary name first, so a crash cannot leave half a file.
        let _ = std::thread::Builder::new().name("typothek-thumbs-save".into()).spawn(move || {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, out).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }
}
