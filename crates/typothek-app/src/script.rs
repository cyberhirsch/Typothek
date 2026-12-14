//! Scripted input (`--script file`): plays clicks, drags, keys and text into
//! the window as if a person made them, and takes screenshots in between.
//! Used to test the interface without touching the real mouse.
//!
//! One step per line; positions are in points from the top-left corner:
//!
//! ```text
//! ready                  wait until every visible line is drawn
//! wait 10                wait 10 frames
//! move 300 200           move the pointer
//! click 300 200          left click
//! rclick 300 200         right click
//! dclick 300 200         double click
//! drag 300 200 60 110    press at the first point, release at the second
//! scroll -400            turn the wheel (negative = content moves up)
//! sscroll 120            turn the wheel with Shift held
//! key ArrowDown          press a key; modifiers first: key ctrl+F
//! text hello world       type text
//! shot out.png           save a screenshot
//! ```

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Vec2};

enum Step {
    /// Events for one frame.
    Frame(Vec<Event>),
    Ready,
    Shot(PathBuf),
}

pub struct Script {
    steps: VecDeque<Step>,
    #[allow(dead_code)]
    pointer: Pos2,
    ready_frames: u32,
    waited: u32,
    shot: Option<Arc<AtomicBool>>,
    pub errors: Vec<String>,
}

fn point(parts: &[&str], at: usize) -> Option<Pos2> {
    Some(Pos2::new(parts.get(at)?.parse().ok()?, parts.get(at + 1)?.parse().ok()?))
}

fn press(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

impl Script {
    pub fn load(path: &PathBuf) -> Script {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut s = Script {
            steps: VecDeque::new(),
            pointer: Pos2::ZERO,
            ready_frames: 0,
            waited: 0,
            shot: None,
            errors: Vec::new(),
        };
        if text.is_empty() {
            s.errors.push(format!("cannot read script {}", path.display()));
        }
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if s.parse(line).is_none() {
                s.errors.push(format!("bad step: {line}"));
            }
        }
        s
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.steps.push_back(Step::Frame(events));
    }

    fn idle(&mut self, frames: u32) {
        for _ in 0..frames {
            self.frame(Vec::new());
        }
    }

    fn click(&mut self, pos: Pos2, button: PointerButton, times: u32) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.idle(1);
        for _ in 0..times {
            self.frame(vec![press(pos, button, true)]);
            self.frame(vec![press(pos, button, false)]);
        }
        self.idle(3);
    }

    fn parse(&mut self, line: &str) -> Option<()> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let rest = line[parts[0].len()..].trim();
        match parts[0] {
            "ready" => self.steps.push_back(Step::Ready),
            "wait" => self.idle(parts.get(1)?.parse().ok()?),
            "move" => {
                let p = point(&parts, 1)?;
                self.frame(vec![Event::PointerMoved(p)]);
                self.idle(2);
            }
            "click" => self.click(point(&parts, 1)?, PointerButton::Primary, 1),
            "rclick" => self.click(point(&parts, 1)?, PointerButton::Secondary, 1),
            "dclick" => self.click(point(&parts, 1)?, PointerButton::Primary, 2),
            "drag" => {
                let (a, b) = (point(&parts, 1)?, point(&parts, 3)?);
                self.frame(vec![Event::PointerMoved(a)]);
                self.idle(1);
                self.frame(vec![press(a, PointerButton::Primary, true)]);
                for i in 1..=12 {
                    self.frame(vec![Event::PointerMoved(a + (b - a) * (i as f32 / 12.0))]);
                }
                self.idle(2);
                self.frame(vec![press(b, PointerButton::Primary, false)]);
                self.idle(3);
            }
            "scroll" => {
                let dy: f32 = parts.get(1)?.parse().ok()?;
                self.frame(vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, dy),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                }]);
                self.idle(3);
            }
            "sscroll" => {
                let dy: f32 = parts.get(1)?.parse().ok()?;
                self.frame(vec![
                    Event::ModifiersChanged(Modifiers::SHIFT),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(0.0, dy),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::SHIFT,
                    },
                ]);
                self.idle(12);
                self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
                self.idle(2);
            }
            "key" => {
                let mut modifiers = Modifiers::NONE;
                let mut key = None;
                for part in rest.split('+') {
                    match part.to_ascii_lowercase().as_str() {
                        "ctrl" => {
                            modifiers.ctrl = true;
                            modifiers.command = true;
                        }
                        "shift" => modifiers.shift = true,
                        "alt" => modifiers.alt = true,
                        _ => key = egui::Key::from_name(part),
                    }
                }
                let key = key?;
                let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
                self.frame(vec![ev(true)]);
                self.frame(vec![ev(false)]);
                self.idle(2);
            }
            "text" => {
                self.frame(vec![Event::Text(rest.to_owned())]);
                self.idle(2);
            }
            "shot" => self.steps.push_back(Step::Shot(PathBuf::from(rest))),
            _ => return None,
        }
        Some(())
    }

    /// Adds this frame's events to the input. `ready` says whether the view
    /// is complete. False when the script has ended.
    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, ready: bool) -> bool {
        if let Some(done) = &self.shot {
            if !done.load(Ordering::Relaxed) {
                return true;
            }
            self.shot = None;
        }
        match self.steps.front() {
            None => return false,
            Some(Step::Ready) => {
                self.ready_frames = if ready { self.ready_frames + 1 } else { 0 };
                self.waited += 1;
                // Ten seconds at most: a file that cannot be read never gets ready.
                if self.ready_frames >= 6 || self.waited > 1200 {
                    self.ready_frames = 0;
                    self.waited = 0;
                    self.steps.pop_front();
                }
            }
            Some(Step::Shot(_)) => {
                if let Some(Step::Shot(path)) = self.steps.pop_front() {
                    let done = Arc::new(AtomicBool::new(false));
                    let flag = done.clone();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                        move |image| {
                            let _ = crate::bench::write_png(&path, &image);
                            flag.store(true, Ordering::Relaxed);
                        },
                    )));
                    self.shot = Some(done);
                }
            }
            Some(Step::Frame(_)) => {
                if let Some(Step::Frame(events)) = self.steps.pop_front() {
                    for e in events {
                        match &e {
                            Event::PointerMoved(p) => self.pointer = *p,
                            Event::Key { modifiers, pressed: true, .. } => {
                                raw.events.push(Event::ModifiersChanged(*modifiers));
                            }
                            _ => {}
                        }
                        let released = matches!(e, Event::Key { pressed: false, .. });
                        raw.events.push(e);
                        if released {
                            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
                        }
                    }
                }
            }
        }
        true
    }
}
