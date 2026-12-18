//! One thread owns everything that touches the Mac: the screen stream, the
//! accessibility reader and its element handles, and synthetic input. The
//! session sends it jobs; actions run in the order they arrive, which lets the
//! session hand over each tool call while the model is still streaming.

use std::fmt::Write as _;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use core_graphics::display::CGDisplay;
use tokio::sync::oneshot;

use super::AgentEvent;
use super::llm::truncate;
use super::tools::{Action, Direction, Target};
use crate::mac::ax::{self, AxElement, AxReader, Element, Limits, Rect, Snapshot};
use crate::mac::input::{self, Button};
use crate::mac::screen::Screen;

pub struct Observation {
    pub text: String,
    pub jpeg: Option<Vec<u8>>,
    pub app: String,
    pub elements: usize,
    pub settle_ms: u128,
    pub ax_ms: u128,
}

type ActResult = Result<String, String>;

enum Job {
    Begin {
        hint_pid: Option<i32>,
        reply: oneshot::Sender<Result<()>>,
    },
    Observe {
        reply: oneshot::Sender<Observation>,
    },
    Act {
        action: Action,
        reply: oneshot::Sender<ActResult>,
    },
    End,
}

pub struct Worker {
    tx: mpsc::Sender<Job>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    pub fn spawn(events: async_channel::Sender<AgentEvent>) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("mac-worker".into())
            .spawn(move || {
                let mut state = State::new(events, flag.clone());
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Begin { hint_pid, reply } => drop(reply.send(state.begin(hint_pid))),
                        Job::Observe { reply } => drop(reply.send(state.observe())),
                        Job::Act { action, reply } => {
                            let result = if flag.load(Ordering::SeqCst) {
                                Err("stopped by the person".to_string())
                            } else {
                                state.act(action)
                            };
                            state.acted_at = Instant::now();
                            let (ok, text) = match &result {
                                Ok(t) => (true, t.clone()),
                                Err(e) => (false, e.clone()),
                            };
                            state.emit(AgentEvent::ActionResult { ok, text });
                            let _ = reply.send(result);
                        }
                        Job::End => state.screen = None,
                    }
                }
            })
            .expect("spawn mac worker");
        Worker { tx, stop }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn reset_stop(&self) {
        self.stop.store(false, Ordering::SeqCst);
    }

    pub async fn begin(&self, hint_pid: Option<i32>) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Job::Begin { hint_pid, reply });
        rx.await?
    }

    pub async fn observe(&self) -> Result<Observation> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Job::Observe { reply });
        Ok(rx.await?)
    }

    pub fn act(&self, action: Action) -> oneshot::Receiver<ActResult> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Job::Act { action, reply });
        rx
    }

    pub fn end(&self) {
        let _ = self.tx.send(Job::End);
    }
}

struct State {
    events: async_channel::Sender<AgentEvent>,
    stop: Arc<AtomicBool>,
    screen: Option<Screen>,
    reader: AxReader,
    display: Rect,
    elements: Vec<Element>,
    window: Option<Rect>,
    /// The app the agent is working in; keystrokes go here.
    target: Option<(i32, String)>,
    me: i32,
    /// When the last action finished; observing waits for the screen to react.
    acted_at: Instant,
    /// Where Letmedive's own cursor (drawn by the overlay) is.
    agent_pos: (f64, f64),
}

/// Roles where an accessibility press is a click, so the person's pointer
/// never has to move.
const PRESSABLE: &[&str] = &[
    "button",
    "link",
    "check box",
    "radio button",
    "tab",
    "menu item",
    "menu bar item",
    "pop up button",
    "menu button",
    "disclosure triangle",
    "switch",
    "toggle",
    "dock item",
];

struct Hit {
    at: (f64, f64),
    what: String,
    element: Option<(String, AxElement)>,
}

fn main_display() -> Rect {
    let b = CGDisplay::main().bounds();
    Rect {
        x: b.origin.x,
        y: b.origin.y,
        w: b.size.width,
        h: b.size.height,
    }
}

fn describe(e: &Element) -> String {
    if e.label.is_empty() {
        format!("[{}] {}", e.id, e.role)
    } else {
        format!("[{}] {} \"{}\"", e.id, e.role, e.label)
    }
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl State {
    fn new(events: async_channel::Sender<AgentEvent>, stop: Arc<AtomicBool>) -> Self {
        State {
            events,
            stop,
            screen: None,
            reader: AxReader::default(),
            display: main_display(),
            elements: Vec::new(),
            window: None,
            target: None,
            me: std::process::id() as i32,
            acted_at: Instant::now(),
            agent_pos: (0.0, 0.0),
        }
    }

    fn emit(&self, event: AgentEvent) {
        let _ = self.events.try_send(event);
    }

    fn announce(&self, label: impl Into<String>) {
        self.emit(AgentEvent::Action {
            label: label.into(),
        });
    }

    fn begin(&mut self, hint_pid: Option<i32>) -> Result<()> {
        if !ax::is_trusted(true) {
            bail!(
                "Letmedive needs Accessibility access. Allow it in System Settings → Privacy & Security → Accessibility, then try again."
            );
        }
        self.display = main_display();
        self.acted_at = Instant::now();
        self.agent_pos = input::cursor_location().unwrap_or(self.display.center());
        self.emit(AgentEvent::Cursor {
            x: self.agent_pos.0,
            y: self.agent_pos.1,
            ms: 0,
        });
        if let Some(pid) = hint_pid.filter(|p| *p != self.me) {
            self.target = Some((pid, ax::app_name(pid).unwrap_or_default()));
        }
        if self.screen.is_none() {
            match Screen::start() {
                Ok(screen) => {
                    if let Err(e) = screen.first_frame(Duration::from_millis(1500)) {
                        self.emit(AgentEvent::Status(format!("{e:#}")));
                    }
                    self.screen = Some(screen);
                }
                Err(e) => self.emit(AgentEvent::Status(format!(
                    "No screen capture ({e:#}); using accessibility only"
                ))),
            }
        }
        Ok(())
    }

    fn observe(&mut self) -> Observation {
        let settle = self
            .screen
            .as_ref()
            .map(|s| {
                s.settle(
                    self.acted_at,
                    Duration::from_millis(200),
                    Duration::from_millis(350),
                    Duration::from_millis(2500),
                )
            })
            .unwrap_or_default();
        if let Some((pid, name)) = ax::focused_app().filter(|(pid, _)| *pid != self.me) {
            self.target = Some((pid, name));
        }
        let snap = match &self.target {
            Some((pid, name)) => self
                .reader
                .snapshot(*pid, name, self.display, &Limits::default()),
            None => Snapshot::default(),
        };
        let text = self.format_observation(&snap);
        let jpeg = self
            .screen
            .as_ref()
            .and_then(|s| s.latest())
            .and_then(|f| f.to_jpeg(72).ok());
        self.window = snap.window_frame;
        let obs = Observation {
            text,
            jpeg,
            app: snap.app_name.clone(),
            elements: snap.elements.len(),
            settle_ms: settle.as_millis(),
            ax_ms: snap.took.as_millis(),
        };
        self.elements = snap.elements;
        obs
    }

    fn to_grid(&self, (x, y): (f64, f64)) -> (i64, i64) {
        let d = self.display;
        (
            ((x - d.x) / d.w * 1000.0).round() as i64,
            ((y - d.y) / d.h * 1000.0).round() as i64,
        )
    }

    /// Mean brightness, 0 to 1, of the screen in a 200×60 point box around a
    /// point, from the newest frame.
    fn brightness_at(&self, (x, y): (f64, f64)) -> Option<f64> {
        let frame = self.screen.as_ref()?.latest()?;
        let d = self.display;
        let sx = frame.width as f64 / d.w;
        let sy = frame.height as f64 / d.h;
        let (cx, cy) = ((x - d.x) * sx, (y - d.y) * sy);
        let (hw, hh) = (100.0 * sx, 30.0 * sy);
        let (x0, x1) = (
            (cx - hw).max(0.0) as usize,
            ((cx + hw) as usize).min(frame.width),
        );
        let (y0, y1) = (
            (cy - hh).max(0.0) as usize,
            ((cy + hh) as usize).min(frame.height),
        );
        let (mut sum, mut n) = (0.0, 0usize);
        for row in (y0..y1).step_by(4) {
            for col in (x0..x1).step_by(4) {
                let i = row * frame.bytes_per_row + col * 4;
                let px = &frame.bgra[i..i + 3];
                sum += 0.0722 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.2126 * px[2] as f64;
                n += 1;
            }
        }
        (n > 0).then(|| sum / n as f64 / 255.0)
    }

    fn to_pt(&self, gx: f64, gy: f64) -> (f64, f64) {
        let d = self.display;
        (
            d.x + gx.clamp(0.0, 1000.0) / 1000.0 * d.w,
            d.y + gy.clamp(0.0, 1000.0) / 1000.0 * d.h,
        )
    }

    fn on_screen(&self, (x, y): (f64, f64)) -> bool {
        let d = self.display;
        x >= d.x && y >= d.y && x < d.x + d.w && y < d.y + d.h
    }

    fn format_observation(&self, snap: &Snapshot) -> String {
        let mut s = String::new();
        if snap.pid == 0 {
            s.push_str("No app has keyboard focus.\n");
        } else if snap.window_title.is_empty() {
            let _ = writeln!(s, "Frontmost app: {}", snap.app_name);
        } else {
            let _ = writeln!(
                s,
                "Frontmost app: {}, window \"{}\"",
                snap.app_name, snap.window_title
            );
        }
        let _ = writeln!(
            s,
            "Screen: {:.0}x{:.0} points. All coordinates are on the 0-1000 grid.",
            self.display.w, self.display.h
        );
        if let Some(f) = snap.elements.iter().find(|e| e.focused) {
            let _ = writeln!(s, "Keyboard focus: {}", describe(f));
        }
        if snap.elements.is_empty() {
            s.push_str("No interactive elements found; use x and y from the screenshot.\n");
        } else {
            s.push_str("Elements (ids are valid for this turn only):\n");
            for e in &snap.elements {
                let (gx, gy) = self.to_grid(e.frame.center());
                s.push_str(&describe(e));
                if let Some(v) = e.value.as_ref().filter(|v| **v != e.label) {
                    let _ = write!(s, " value=\"{v}\"");
                }
                let _ = write!(s, " @({gx},{gy})");
                if !e.enabled {
                    s.push_str(" disabled");
                }
                if e.focused {
                    s.push_str(" focused");
                }
                s.push('\n');
            }
        }
        if !snap.text.is_empty() {
            let _ = writeln!(s, "Visible text: {}", snap.text);
        }
        s
    }

    fn element(&self, id: usize) -> Result<&Element, String> {
        self.elements
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| format!("there is no element [{id}] in the latest observation"))
    }

    fn resolve(&self, target: &Target) -> Result<Hit, String> {
        match *target {
            Target::Element(id) => {
                let e = self.element(id)?;
                Ok(Hit {
                    at: e.frame.center(),
                    what: describe(e),
                    element: Some((e.role.clone(), e.ax.clone())),
                })
            }
            Target::Grid(gx, gy) => Ok(Hit {
                at: self.to_pt(gx, gy),
                what: format!("({gx:.0}, {gy:.0})"),
                element: None,
            }),
        }
    }

    /// Glide Letmedive's own cursor to `to` and wait until it gets there, so
    /// the click lands as the person sees the cursor arrive.
    fn move_cursor(&mut self, to: (f64, f64)) {
        let (fx, fy) = self.agent_pos;
        let dist = ((to.0 - fx).powi(2) + (to.1 - fy).powi(2)).sqrt();
        let ms = if dist < 2.0 {
            0
        } else {
            (260.0 + dist * 0.35).clamp(260.0, 600.0) as u64
        };
        self.emit(AgentEvent::Cursor {
            x: to.0,
            y: to.1,
            ms,
        });
        sleep(Duration::from_millis(ms));
        self.agent_pos = to;
    }

    /// A real click at `at`. The person's pointer comes back right after.
    fn click_at(&self, at: (f64, f64), button: Button, count: u32) -> Result<(), String> {
        if self.stop.load(Ordering::SeqCst) {
            return Err("stopped by the person".into());
        }
        input::click(at.0, at.1, button, count).map_err(err)?;
        self.emit(AgentEvent::Click { x: at.0, y: at.1 });
        Ok(())
    }

    /// Keystrokes go to the key window. If Letmedive's own panel has it, hand
    /// focus back to the app the agent is working in.
    fn ensure_keyboard_target(&self) {
        let focused = ax::focused_app().map(|(pid, _)| pid);
        if (focused.is_none() || focused == Some(self.me))
            && let Some((pid, _)) = &self.target
        {
            ax::activate(*pid);
            sleep(Duration::from_millis(150));
        }
    }

    fn act(&mut self, action: Action) -> Result<String, String> {
        match action {
            Action::Click {
                target,
                button,
                count,
            } => {
                let hit = self.resolve(&target)?;
                let verb = match (button.as_str(), count) {
                    ("right", _) => "right-click",
                    (_, 2) => "double-click",
                    _ => "click",
                };
                let what = hit.what.clone();
                self.announce(format!("{}{} {what}", verb[..1].to_uppercase(), &verb[1..]));
                let on_screen = self.on_screen(hit.at);
                if on_screen {
                    self.move_cursor(hit.at);
                }
                if let Some((role, ax)) = &hit.element {
                    let pressed = match verb {
                        "click" if PRESSABLE.contains(&role.as_str()) => ax.perform("AXPress"),
                        "right-click" => ax.perform("AXShowMenu"),
                        _ => false,
                    };
                    if pressed {
                        self.emit(AgentEvent::Click {
                            x: hit.at.0,
                            y: hit.at.1,
                        });
                        return Ok(format!("{verb}ed {what}"));
                    }
                }
                if !on_screen {
                    return Err(format!("{what} is off-screen; scroll to it first"));
                }
                self.click_at(hit.at, Button::parse(Some(&button)), count)?;
                Ok(format!("{verb}ed {what}"))
            }
            Action::Type {
                text,
                element,
                submit,
            } => {
                if let Some(id) = element {
                    let hit = self.resolve(&Target::Element(id))?;
                    self.announce(format!("Click {}", hit.what));
                    if self.on_screen(hit.at) {
                        self.move_cursor(hit.at);
                        self.click_at(hit.at, Button::Left, 1)?;
                        sleep(Duration::from_millis(60));
                    } else if let Some((_, ax)) = &hit.element {
                        ax.set_bool("AXFocused", true);
                    }
                }
                self.announce(format!("Type \"{}\"", truncate(&text, 48)));
                self.ensure_keyboard_target();
                input::type_text(&text).map_err(err)?;
                if submit {
                    sleep(Duration::from_millis(40));
                    input::press_key("Return").map_err(err)?;
                }
                Ok(format!(
                    "typed {} characters{}",
                    text.chars().count(),
                    if submit { " and pressed Return" } else { "" }
                ))
            }
            Action::Key(key) => {
                self.announce(format!("Press {key}"));
                self.ensure_keyboard_target();
                input::press_key(&key).map_err(err)?;
                Ok(format!("pressed {key}"))
            }
            Action::Scroll {
                direction,
                amount,
                target,
            } => {
                let p = match &target {
                    Some(t) => self.resolve(t)?.at,
                    None => self.window.unwrap_or(self.display).center(),
                };
                let dist = (amount.clamp(0.1, 5.0) * self.display.h) as i32;
                let (dx, dy, name) = match direction {
                    Direction::Down => (0, dist, "down"),
                    Direction::Up => (0, -dist, "up"),
                    Direction::Right => (dist, 0, "right"),
                    Direction::Left => (-dist, 0, "left"),
                };
                self.announce(format!("Scroll {name}"));
                self.move_cursor(p);
                input::scroll(p.0, p.1, dx, dy).map_err(err)?;
                Ok(format!("scrolled {name}"))
            }
            Action::Drag { from, to } => {
                let (a, b) = (self.to_pt(from.0, from.1), self.to_pt(to.0, to.1));
                self.announce("Drag");
                self.move_cursor(a);
                self.emit(AgentEvent::Cursor {
                    x: b.0,
                    y: b.1,
                    ms: 140,
                });
                input::drag(a, b).map_err(err)?;
                self.agent_pos = b;
                Ok("dragged".into())
            }
            Action::OpenApp { app, url } => {
                self.announce(match &url {
                    Some(u) => format!("Open {app}: {}", truncate(u, 48)),
                    None => format!("Open {app}"),
                });
                let mut cmd = Command::new("/usr/bin/open");
                cmd.arg("-a").arg(&app);
                if let Some(u) = &url {
                    cmd.arg(u);
                }
                let out = cmd
                    .output()
                    .map_err(|e| format!("could not run open: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "could not open {app}: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                // Wait for it to come forward so the next observation shows it.
                let wanted = app.to_lowercase();
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(4) {
                    if let Some((pid, name)) = ax::focused_app().filter(|(pid, _)| *pid != self.me)
                    {
                        let lower = name.to_lowercase();
                        if lower.contains(&wanted) || wanted.contains(&lower) {
                            self.target = Some((pid, name));
                            break;
                        }
                    }
                    sleep(Duration::from_millis(60));
                }
                Ok(format!("opened {app}"))
            }
            Action::Wait(seconds) => {
                let s = seconds.clamp(0.1, 5.0);
                self.announce(format!("Wait {s:.1}s"));
                sleep(Duration::from_secs_f64(s));
                Ok(format!("waited {s:.1}s"))
            }
            Action::Point { x, y, label } => {
                let (px, py) = self.to_pt(x, y);
                self.announce(format!("Point: {label}"));
                self.move_cursor((px, py));
                self.emit(AgentEvent::Point {
                    x: px,
                    y: py,
                    label,
                });
                Ok("highlighted it on screen".into())
            }
            Action::Say { text, at } => {
                let (gx, gy) = at.unwrap_or((500.0, 400.0));
                let (x, y) = self.to_pt(gx, gy);
                self.emit(AgentEvent::Bubble {
                    x,
                    y,
                    light: self.brightness_at((x, y)).is_none_or(|b| b > 0.5),
                    text,
                });
                Ok("shown on screen".into())
            }
            Action::Done(_) => Ok("finished".into()),
        }
    }
}
