//! Typothek — font manager for Windows.
//!
//! Usage: typothek [--db <file>] [--dir <folder>]... [--threads N]
//!                 [--view list|grid] [--select <family>] [--expand] [--light]
//!                 [--text <preview text>] [--filter "group=key|key;group=key"]
//!                 [--bench <out.json>] [--screenshot <out.png>] [--script <steps.txt>]
//!                 [--software] [--no-vsync] [--no-defaults]

// No console window beside the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod bench;
mod detail;
mod dialogs;
mod preview;
mod script;
mod sidebar;
mod thumbs;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;
use typothek_core::db::Db;
use typothek_core::scan::{self, ScanOptions};
use typothek_core::watch::SourceWatcher;

use app::{App, BgCmd, BgMsg, StartOptions, View};

fn watcher_for(db: &Db) -> Option<SourceWatcher> {
    let folders: Vec<PathBuf> = db.sources().map(|s| s.into_iter().map(|s| s.path).collect()).unwrap_or_default();
    SourceWatcher::new(&folders).ok()
}

/// Scans at start-up, then again whenever a source folder changes or the
/// app asks for it.
fn background(db_path: PathBuf, tx: mpsc::Sender<BgMsg>, cmd: mpsc::Receiver<BgCmd>, ctx: egui::Context) {
    let mut db = match Db::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            let _ = tx.send(BgMsg::Error(e.to_string()));
            return;
        }
    };
    // Started before the first scan so no change in between is lost.
    let mut watcher = watcher_for(&db);
    let cancel = AtomicBool::new(false);
    loop {
        let result = scan::scan(&mut db, &ScanOptions::default(), &cancel, &mut |p| {
            let _ = tx.send(BgMsg::Progress(p.clone()));
            ctx.request_repaint();
        });
        let msg = match result {
            Ok(summary) => BgMsg::Done(summary),
            Err(e) => BgMsg::Error(e.to_string()),
        };
        if tx.send(msg).is_err() {
            return;
        }
        ctx.request_repaint();
        // Wait for a change on disk or a request from the app.
        loop {
            match cmd.try_recv() {
                Ok(BgCmd::Rescan) => {
                    watcher = watcher_for(&db);
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            match &watcher {
                Some(w) => {
                    if w.next_batch(Duration::from_millis(400), Duration::from_millis(500)).is_some() {
                        break;
                    }
                }
                None => std::thread::sleep(Duration::from_millis(400)),
            }
        }
    }
}

fn main() -> eframe::Result {
    let t0 = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = StartOptions {
        t0,
        db_path: Db::default_path(),
        threads: std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(2, 8),
        bench: None,
        screenshot: None,
        script: None,
        select: None,
        view: None,
        expand_all: false,
        light: false,
        text: None,
        filter: None,
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    // For tests: draw on the software renderer; do not wait for the screen refresh.
    let (mut software, mut vsync) = (false, true);
    // Leave Windows' own font folders out of the library.
    let mut defaults = true;
    let mut i = 0;
    while i < args.len() {
        let val = args.get(i + 1).cloned().unwrap_or_default();
        let mut used = true;
        match args[i].as_str() {
            "--db" => opts.db_path = val.into(),
            "--dir" => dirs.push(val.into()),
            "--threads" => opts.threads = val.parse().unwrap_or(opts.threads).clamp(1, 32),
            "--bench" => opts.bench = Some(val.into()),
            "--screenshot" => opts.screenshot = Some(val.into()),
            "--script" => opts.script = Some(val.into()),
            "--select" => opts.select = Some(val),
            "--text" => opts.text = Some(val),
            "--filter" => opts.filter = Some(val),
            "--view" => opts.view = Some(if val == "grid" { View::Grid } else { View::List }),
            other => {
                used = false;
                match other {
                    "--expand" => opts.expand_all = true,
                    "--light" => opts.light = true,
                    "--software" => software = true,
                    "--no-vsync" => vsync = false,
                    "--no-defaults" => defaults = false,
                    _ => eprintln!("unknown argument: {other}"),
                }
            }
        }
        i += if used { 2 } else { 1 };
    }

    let db = match Db::open(&opts.db_path).and_then(|db| {
        if defaults {
            db.ensure_default_sources()?;
        }
        for d in &dirs {
            let d = std::path::absolute(d).unwrap_or_else(|_| d.clone());
            db.add_source(&d, "folder", false)?;
        }
        Ok(db)
    }) {
        Ok(db) => db,
        Err(e) => {
            let text = format!("Typothek cannot open its library at {}:\n{e}", opts.db_path.display());
            eprintln!("{text}");
            rfd::MessageDialog::new().set_title("Typothek").set_description(text).show();
            std::process::exit(1);
        }
    };

    let mut native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 950.0])
            .with_min_inner_size([900.0, 480.0])
            .with_title("Typothek"),
        ..Default::default()
    };
    if !vsync {
        native.wgpu_options.surface.present_mode = eframe::egui_wgpu::wgpu::PresentMode::AutoNoVsync;
    }
    if software {
        use eframe::egui_wgpu::{WgpuSetup, wgpu};
        if let WgpuSetup::CreateNew(setup) = &mut native.wgpu_options.wgpu_setup {
            setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, _surface| {
                let cpu = adapters.iter().find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu);
                for a in adapters {
                    let i = a.get_info();
                    eprintln!("adapter: {} ({:?}, {:?})", i.name, i.device_type, i.backend);
                }
                cpu.cloned().ok_or_else(|| "no software renderer found".to_string())
            }));
        }
    }
    eframe::run_native(
        "Typothek",
        native,
        Box::new(move |cc| {
            let (tx, rx) = mpsc::channel();
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (path, ctx, tx2, tx3) = (opts.db_path.clone(), cc.egui_ctx.clone(), tx.clone(), tx.clone());
            let _ = std::thread::Builder::new()
                .name("typothek-scan".into())
                .spawn(move || background(path, tx2, cmd_rx, ctx));
            // Fonts installed or removed by other programs.
            let ctx = cc.egui_ctx.clone();
            let _ = std::thread::Builder::new().name("typothek-registry".into()).spawn(move || {
                typothek_core::activate::watch_registry(|| {
                    // Our own changes arrive here too; a short pause folds a
                    // batch into one refresh.
                    std::thread::sleep(Duration::from_millis(300));
                    let alive = tx.send(BgMsg::FontsChanged).is_ok();
                    ctx.request_repaint();
                    alive
                });
            });
            Ok(Box::new(App::new(cc, opts, db, rx, tx3, cmd_tx)))
        }),
    )
}
