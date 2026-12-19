//! One thread owns everything that touches the Mac: the screen stream, the
//! accessibility reader and its element handles, and synthetic input. The
//! session sends it jobs; actions run in the order they arrive, which lets the
//! session hand over each tool call while the model is still streaming.

use std::cell::Cell;
use std::fmt::Write as _;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use core_graphics::display::CGDisplay;
use tokio::sync::oneshot;

use super::llm::truncate;
use super::settings::{self, Speed};
use super::tools::{Action, Direction, SettingsChange, Shape, Target};
use super::{AgentEvent, DRAW_MS};
use crate::mac::ax::{self, AxElement, AxReader, Element, Limits, Rect, Snapshot};
use crate::mac::input::{self, Button};
use crate::mac::screen::Screen;
use crate::mac::watch;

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
    approve: Arc<AtomicBool>,
}

const SKIPPED: &str = "skipped: the person took over the mouse or keyboard, so this plan may be out of date. Look at the new screen first";

impl Worker {
    pub fn spawn(events: async_channel::Sender<AgentEvent>) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let stop = Arc::new(AtomicBool::new(false));
        let approve = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let approved = approve.clone();
        std::thread::Builder::new()
            .name("mac-worker".into())
            .spawn(move || {
                let mut state = State::new(events, flag.clone(), approved);
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Begin { hint_pid, reply } => drop(reply.send(state.begin(hint_pid))),
                        Job::Observe { reply } => {
                            // Let the person finish, so the model sees what they did.
                            state.wait_for_person();
                            let mut obs = state.observe();
                            if state.interrupted.replace(false) {
                                obs.text.insert_str(
                                    0,
                                    "Note: the person just used the mouse or keyboard, and your remaining actions were skipped. The screen may have changed.\n",
                                );
                            }
                            drop(reply.send(obs))
                        }
                        Job::Act { action, reply } => {
                            let result = if flag.load(Ordering::SeqCst) {
                                Err("stopped by the person".to_string())
                            } else if state.interrupted.get() || state.wait_for_person() {
                                Err(SKIPPED.to_string())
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
        Worker { tx, stop, approve }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// End a review's countdown early.
    pub fn approve(&self) {
        self.approve.store(true, Ordering::SeqCst);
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
    approve: Arc<AtomicBool>,
    /// The person took over since the last observation; skip queued actions.
    interrupted: Cell<bool>,
    /// When the person last let a review go ahead.
    reviewed_at: Option<Instant>,
    /// Drawing ids keep counting across tasks, since drawings outlive them.
    drawings: usize,
}

/// Buttons that send, buy, or permanently delete. Clicking one without a
/// review first gets a review anyway.
const RISKY: &[&str] = &[
    "send",
    "post",
    "publish",
    "tweet",
    "buy",
    "purchase",
    "pay",
    "place order",
    "checkout",
    "empty trash",
    "erase",
    "delete permanently",
    "delete immediately",
];

fn risky(label: &str) -> bool {
    let label = label.trim().to_lowercase();
    RISKY.iter().any(|w| {
        label == *w
            || label
                .strip_prefix(w)
                .is_some_and(|rest| rest.starts_with([' ', '…', '.']))
    })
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
    fn new(
        events: async_channel::Sender<AgentEvent>,
        stop: Arc<AtomicBool>,
        approve: Arc<AtomicBool>,
    ) -> Self {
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
            approve,
            interrupted: Cell::new(false),
            reviewed_at: None,
            drawings: 0,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// While the person uses the mouse or keyboard, wait until they have been
    /// still for a moment. Returns whether it waited; then the actions the
    /// model planned before may no longer fit the screen.
    fn wait_for_person(&self) -> bool {
        if !watch::person_active() {
            return false;
        }
        self.emit(AgentEvent::Paused(true));
        while watch::person_active() && !self.stopped() {
            sleep(Duration::from_millis(50));
        }
        self.emit(AgentEvent::Paused(false));
        self.interrupted.set(true);
        true
    }

    /// Show what is about to happen and give the person a few seconds to
    /// cancel (which stops the task) or wave it through.
    fn review(&mut self, what: &str) -> Result<(), String> {
        let seconds = settings::speed().review_seconds();
        self.announce(format!("Waiting for you: {what}"));
        self.approve.store(false, Ordering::SeqCst);
        self.emit(AgentEvent::Review {
            action: what.to_string(),
            seconds,
        });
        let started = Instant::now();
        while started.elapsed().as_secs_f64() < seconds {
            if self.stopped() {
                self.emit(AgentEvent::ReviewDone);
                return Err(format!("the person cancelled: {what}"));
            }
            if self.approve.swap(false, Ordering::SeqCst) {
                break;
            }
            sleep(Duration::from_millis(40));
        }
        self.emit(AgentEvent::ReviewDone);
        // Reaching for Cancel or "Do it now" isn't taking over.
        watch::forget_person();
        self.interrupted.set(false);
        self.reviewed_at = Some(Instant::now());
        Ok(())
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
        // Typing or clicking the request just now isn't taking over.
        watch::forget_person();
        self.interrupted.set(false);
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
            ((260.0 + dist * 0.35).clamp(260.0, 600.0) * settings::speed().glide_factor()) as u64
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
        if self.stopped() {
            return Err("stopped by the person".into());
        }
        if self.wait_for_person() {
            return Err(SKIPPED.into());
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
                if let Target::Element(id) = target {
                    let label = self.element(id)?.label.clone();
                    if risky(&label) {
                        if self
                            .reviewed_at
                            .is_none_or(|t| t.elapsed() > Duration::from_secs(60))
                        {
                            self.review(&format!("Click \"{label}\""))?;
                        }
                        self.reviewed_at = None;
                    }
                }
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
                // In pieces, so the person can take over mid-way, and slower
                // when they asked for deliberate.
                let (piece, pause) = match settings::speed() {
                    Speed::Deliberate => (2, 45),
                    _ => (24, 0),
                };
                let chars: Vec<char> = text.chars().collect();
                for (k, chunk) in chars.chunks(piece).enumerate() {
                    if k > 0 && self.wait_for_person() {
                        let rest: String = chars[k * piece..].iter().collect();
                        return Err(format!(
                            "stopped typing because the person took over; if the screen still fits, type exactly this remainder: {rest:?}"
                        ));
                    }
                    if self.stopped() {
                        return Err("stopped by the person".into());
                    }
                    input::type_text(&chunk.iter().collect::<String>()).map_err(err)?;
                    sleep(Duration::from_millis(pause));
                }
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
            Action::Say {
                text,
                at,
                background,
                text_color,
            } => {
                let (gx, gy) = at.unwrap_or((500.0, 400.0));
                let (x, y) = self.to_pt(gx, gy);
                let saved = settings::load();
                let pick = |given: Option<String>, saved: String| {
                    given.or_else(|| (!saved.is_empty()).then_some(saved))
                };
                self.emit(AgentEvent::Bubble {
                    x,
                    y,
                    light: self.brightness_at((x, y)).is_none_or(|b| b > 0.5),
                    text,
                    background: pick(background, saved.reply_background),
                    text_color: pick(text_color, saved.reply_text),
                });
                Ok("shown on screen".into())
            }
            Action::Draw { shape, color, text } => {
                self.drawings += 1;
                let id = self.drawings;
                let p = |g: (f64, f64)| self.to_pt(g.0, g.1);
                let (kind, shape, start, end) = match shape {
                    Shape::Circle { at, size } => {
                        let c = p(at);
                        let r = size / 1000.0 * self.display.w;
                        let start = (c.0 + r * (-1.9f64).cos(), c.1 + r * (-1.9f64).sin());
                        ("circle", Shape::Circle { at: c, size: r }, start, start)
                    }
                    Shape::Box { from, to } => {
                        let (a, b) = (p(from), p(to));
                        ("box", Shape::Box { from: a, to: b }, a, a)
                    }
                    Shape::Arrow { from, to } => {
                        let (a, b) = (p(from), p(to));
                        ("arrow", Shape::Arrow { from: a, to: b }, a, b)
                    }
                    Shape::Underline { from, to } => {
                        let (a, b) = (p(from), p(to));
                        ("underline", Shape::Underline { from: a, to: b }, a, b)
                    }
                    Shape::Note { at } => {
                        let c = p(at);
                        ("note", Shape::Note { at: c }, c, c)
                    }
                };
                let article = if kind.starts_with(['a', 'u']) {
                    "an"
                } else {
                    "a"
                };
                self.announce(if text.is_empty() {
                    format!("Draw {article} {kind}")
                } else {
                    format!("Draw {article} {kind}: {}", truncate(&text, 40))
                });
                self.move_cursor(start);
                self.emit(AgentEvent::Draw {
                    id,
                    shape,
                    color,
                    text,
                });
                // The overlay's cursor traces the stroke as it appears.
                sleep(Duration::from_millis(DRAW_MS));
                self.emit(AgentEvent::Cursor {
                    x: end.0,
                    y: end.1,
                    ms: 0,
                });
                self.agent_pos = end;
                Ok(format!("drew {kind} #{id}"))
            }
            Action::ClearDrawings(ids) => {
                self.announce("Clear drawings");
                let what = if ids.is_empty() {
                    "cleared everything drawn on screen".to_string()
                } else {
                    format!("cleared {ids:?}")
                };
                self.emit(AgentEvent::Clear { ids });
                Ok(what)
            }
            Action::Review(what) => {
                self.review(&what)?;
                Ok(format!(
                    "the person saw \"{what}\" and let it go ahead; do it now"
                ))
            }
            Action::UpdateSettings(change) => {
                self.announce("Save settings");
                update_settings(change)
            }
            Action::Done(_) => Ok("finished".into()),
        }
    }
}

fn update_settings(change: SettingsChange) -> Result<String, String> {
    let mut s = settings::load();
    let mut saved = Vec::new();
    if let Some(text) = change.instructions {
        s.instructions = text.trim().to_string();
        saved.push("standing instructions");
    }
    if let Some(speed) = change.action_speed {
        s.action_speed = Speed::parse(&speed).ok_or_else(|| {
            format!("action_speed must be deliberate, balanced, or fast, not {speed:?}")
        })?;
        saved.push("action speed");
    }
    if let Some(color) = change.reply_background {
        s.reply_background = color.trim().to_string();
        saved.push("message background");
    }
    if let Some(color) = change.reply_text {
        s.reply_text = color.trim().to_string();
        saved.push("message text color");
    }
    if saved.is_empty() {
        return Err("nothing to change".into());
    }
    settings::save(&s).map_err(err)?;
    Ok(format!("saved {}", saved.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::risky;

    #[test]
    fn only_sending_buying_and_permanent_deleting_buttons_are_risky() {
        for label in [
            "Send",
            "send message",
            "Buy Now",
            "Place order",
            "Empty Trash",
            "Delete Immediately…",
        ] {
            assert!(risky(label), "{label}");
        }
        for label in [
            "Sender",
            "Delete",
            "Postcode",
            "Search",
            "Paypal settings",
            "Reply",
        ] {
            assert!(!risky(label), "{label}");
        }
    }
}
