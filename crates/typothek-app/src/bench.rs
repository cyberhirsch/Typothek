//! Self-driving benchmark (`--bench out.json`) and screenshot
//! (`--screenshot out.png`) for checking the budget in PRD section 4.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use eframe::egui;

use crate::app::App;

static SHOT_DONE: AtomicBool = AtomicBool::new(false);

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Wait,
    Slow,
    Fast,
    Typing,
}

pub struct Bench {
    out: PathBuf,
    phase: Phase,
    phase_start: Instant,
    ready_frames: u32,
    pos: f64,
    dir: f64,
    frames: Vec<f32>,
    step: usize,
    step_start: Instant,
    step_ready: Option<Instant>,
    step_ms: Vec<f32>,
    step_frames: u32,
    phase_frames: u32,
    report: Vec<String>,
    /// Longest frame of the phase: interval, the app's share of it, seconds into the phase.
    worst: (f32, f32, f32),
}

fn stats(v: &[f32]) -> String {
    if v.is_empty() {
        return "null".into();
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize];
    format!(
        "{{ \"n\": {}, \"p50\": {:.2}, \"p95\": {:.2}, \"p99\": {:.2}, \"max\": {:.2} }}",
        s.len(),
        p(0.5),
        p(0.95),
        p(0.99),
        s[s.len() - 1]
    )
}

impl Bench {
    pub fn new(out: PathBuf) -> Bench {
        let now = Instant::now();
        Bench {
            out,
            phase: Phase::Wait,
            phase_start: now,
            ready_frames: 0,
            pos: 0.0,
            dir: 1.0,
            frames: Vec::new(),
            step: 0,
            step_start: now,
            step_ready: None,
            step_ms: Vec::new(),
            step_frames: 0,
            phase_frames: 0,
            report: Vec::new(),
            worst: (0.0, 0.0, 0.0),
        }
    }

    fn next(&mut self, app: &mut App, phase: Phase) {
        self.phase = phase;
        self.phase_start = Instant::now();
        self.frames.clear();
        self.worst = (0.0, 0.0, 0.0);
        self.phase_frames = 0;
        self.step = 0;
        self.step_start = self.phase_start;
        self.step_ready = None;
        self.step_ms.clear();
        app.row_frames = 0;
        app.empty_row_frames = 0;
        app.stale_row_frames = 0;
    }

    fn scroll_report(&self, app: &App, name: &str) -> String {
        format!(
            "  \"{name}\": {{ \"frame_interval_ms\": {}, \"longest_frame\": {{ \"interval_ms\": {:.2}, \"app_ms\": {:.2}, \"at_s\": {:.2} }}, \"frames_over_16_7ms\": {}, \"frames_over_33ms\": {}, \"row_frames\": {}, \"empty_row_frames\": {}, \"stale_row_frames\": {} }}",
            stats(&self.frames),
            self.worst.0,
            self.worst.1,
            self.worst.2,
            self.frames.iter().filter(|f| **f > 16.7).count(),
            self.frames.iter().filter(|f| **f > 33.4).count(),
            app.row_frames,
            app.empty_row_frames,
            app.stale_row_frames
        )
    }

    /// Advances the benchmark by one frame. False when it has finished.
    pub fn tick(&mut self, app: &mut App, ctx: &egui::Context) -> bool {
        let now = Instant::now();
        let dt = app.frame_ms as f64 / 1e3;
        // The frames right after a phase change carry the benchmark's own
        // set-up (expanding every family, jumping back to the top), not the app's work.
        self.phase_frames += 1;
        if self.phase_frames > 3 {
            self.frames.push(app.frame_ms);
            if app.frame_ms > self.worst.0 {
                self.worst = (app.frame_ms, app.ui_ms, now.duration_since(self.phase_start).as_secs_f32());
            }
        }
        match self.phase {
            Phase::Wait => {
                let ready = app.was_ready && !app.is_scanning() && app.visible_rows() > 0;
                self.ready_frames = if ready { self.ready_frames + 1 } else { 0 };
                if self.ready_frames == 3 {
                    self.report.push(format!(
                        "  \"start\": {{ \"window_and_gpu_ready_ms\": {:.0}, \"first_frame_ms\": {:.0}, \"first_full_view_ms\": {:.0}, \"visible_rows\": {} }}",
                        app.creator_ms,
                        app.first_frame_ms().unwrap_or(0.0),
                        app.t0.elapsed().as_secs_f64() * 1e3,
                        app.visible_rows()
                    ));
                    app.bench_expand_all();
                    self.report.push(format!(
                        "  \"library\": {{ \"rows\": {}, \"families\": {}, \"faces\": {}, \"preview_threads\": {}, \"pixels_per_point\": {} }}",
                        app.bench_rows(),
                        app.snap.families.len(),
                        app.snap.faces.len(),
                        app.threads,
                        app.ppp
                    ));
                    self.next(app, Phase::Slow);
                }
            }
            Phase::Slow | Phase::Fast => {
                let speed = if self.phase == Phase::Slow { 30.0 } else { 400.0 };
                let max = (app.bench_rows().saturating_sub(app.visible_rows())) as f64;
                self.pos += self.dir * speed * dt;
                // Back and forth: the library here is shorter than the run.
                if self.pos >= max {
                    self.pos = max;
                    self.dir = -1.0;
                } else if self.pos <= 0.0 {
                    self.pos = 0.0;
                    self.dir = 1.0;
                }
                app.bench_scroll_to(self.pos);
                if now.duration_since(self.phase_start).as_secs_f32() > 6.0 {
                    let slow = self.phase == Phase::Slow;
                    let name = if slow { "scroll_30_rows_per_s" } else { "scroll_400_rows_per_s" };
                    let line = self.scroll_report(app, name);
                    self.report.push(line);
                    if !slow {
                        app.bench_scroll_to(0.0);
                    }
                    self.next(app, if slow { Phase::Fast } else { Phase::Typing });
                }
            }
            Phase::Typing => {
                let idle = self.step_ready.is_some_and(|t| now.duration_since(t).as_millis() > 150);
                let begin = idle || (self.step == 0 && now.duration_since(self.phase_start).as_millis() > 300);
                if begin && self.step < 20 {
                    self.step += 1;
                    self.step_start = now;
                    self.step_ready = None;
                    self.step_frames = 0;
                    app.bench_type((b'a' + (self.step % 26) as u8) as char);
                } else if self.step > 0 && self.step_ready.is_none() && app.was_ready
                    && self.step_frames >= 2
                {
                    self.step_ready = Some(now);
                    self.step_ms.push(now.duration_since(self.step_start).as_secs_f32() * 1e3);
                } else if begin {
                    self.report.push(format!(
                        "  \"keystroke_to_all_visible_updated_ms\": {}",
                        stats(&self.step_ms)
                    ));
                    self.report.push(format!(
                        "  \"line_render_us\": {}",
                        stats(&app.previews.render_us)
                    ));
                    let (ws, peak) = memory_mb();
                    self.report.push(format!(
                        "  \"memory_mb\": {{ \"working_set\": {ws}, \"peak_working_set\": {peak}, \"cached_lines\": {}, \"cached_line_mb\": {:.0}, \"thumbnails\": {}, \"thumbnail_mb\": {:.1} }}",
                        app.previews.cached_lines(),
                        app.previews.cached_bytes() as f64 / 1_048_576.0,
                        app.thumbs.len(),
                        app.thumbs.bytes() as f64 / 1_048_576.0
                    ));
                    let _ = std::fs::write(&self.out, format!("{{\n{}\n}}\n", self.report.join(",\n")));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return false;
                }
                self.step_frames += 1;
            }
        }
        true
    }
}

fn memory_mb() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain Win32 query into a zeroed struct of the right size.
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, cb) != 0 {
            return ((c.WorkingSetSize >> 20) as u64, (c.PeakWorkingSetSize >> 20) as u64);
        }
    }
    (0, 0)
}

pub struct Shot {
    path: PathBuf,
    started: Instant,
    ready_frames: u32,
    requested: bool,
}

impl Shot {
    pub fn new(path: PathBuf) -> Shot {
        Shot { path, started: Instant::now(), ready_frames: 0, requested: false }
    }

    /// Requests the screenshot once the view is complete. True when the file
    /// is written.
    pub fn tick(&mut self, ctx: &egui::Context, ready: bool) -> bool {
        self.ready_frames = if ready { self.ready_frames + 1 } else { 0 };
        let timed_out = self.started.elapsed().as_secs() > 20;
        if !self.requested && (self.ready_frames >= 8 || timed_out) {
            self.requested = true;
            let path = self.path.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                move |image| {
                    let _ = write_png(&path, &image);
                    SHOT_DONE.store(true, Ordering::Relaxed);
                },
            )));
        }
        SHOT_DONE.load(Ordering::Relaxed)
    }
}

pub(crate) fn write_png(path: &PathBuf, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, image.resolution()[0] as u32, image.resolution()[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    writer.write_image_data(&bytes)?;
    Ok(())
}
