//! A transparent, click-through window over the whole screen that shows the
//! agent at work: Letmedive's own cursor gliding along an arc with a comet
//! trail, a scan line when it looks at the screen, orbiting sparks while it
//! thinks, ripples and a spark burst on clicks, a breathing glow around the
//! screen edge, and labeled highlights for `point`. ScreenCaptureKit leaves
//! the whole window out of the model's screenshots.

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{
    Context, Hsla, Image, ImageFormat, Pixels, SharedString, Window, div, hsla, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgba,
};

use crate::agent::AgentEvent;
use crate::agent::llm::truncate;

const ACCENT_HUE: f32 = 0.70;

fn accent(alpha: f32) -> Hsla {
    hsla(ACCENT_HUE, 0.95, 0.72, alpha)
}

/// Letmedive's pointer, drawn after Skydive's: a small black arrow with a
/// white outline and a soft shadow. 120×120 px with its tip at (16, 16),
/// drawn at 28×28 points.
static CURSOR: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../assets/cursor.png").to_vec(),
    ))
});
const CURSOR_SIZE: (f32, f32) = (28.0, 28.0);
const CURSOR_TIP: f32 = 16.0 * 28.0 / 120.0;

const RIPPLE: Duration = Duration::from_millis(560);
const TRAIL: Duration = Duration::from_millis(280);
const SCAN: Duration = Duration::from_millis(650);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Looking,
    Thinking,
    Acting,
}

struct Glide {
    from: (f64, f64),
    to: (f64, f64),
    start: Instant,
    ms: u64,
}

impl Glide {
    /// Eased position along a gentle arc, like a hand moving a mouse.
    fn position(&self) -> ((f64, f64), bool) {
        let t = (self.start.elapsed().as_secs_f64() * 1000.0 / self.ms.max(1) as f64).min(1.0);
        let e = if t < 0.5 {
            4.0 * t * t * t
        } else {
            1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
        };
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        // Control point: the midpoint pushed sideways by 12% of the distance.
        let c = (
            self.from.0 + dx / 2.0 - dy * 0.12,
            self.from.1 + dy / 2.0 + dx * 0.12,
        );
        let u = 1.0 - e;
        let p = (
            u * u * self.from.0 + 2.0 * u * e * c.0 + e * e * self.to.0,
            u * u * self.from.1 + 2.0 * u * e * c.1 + e * e * self.to.1,
        );
        (p, t < 1.0)
    }
}

struct Mark {
    at: (f64, f64),
    label: SharedString,
    since: Instant,
}

const MARK_LIFETIME: Duration = Duration::from_secs(8);

pub struct Overlay {
    active: bool,
    phase: Phase,
    phase_since: Instant,
    born: Instant,
    glide: Option<Glide>,
    trail: VecDeque<((f64, f64), Instant)>,
    caption: Option<String>,
    ripples: Vec<((f64, f64), Instant)>,
    marks: Vec<Mark>,
}

impl Overlay {
    pub fn new() -> Self {
        Overlay {
            active: false,
            phase: Phase::Looking,
            phase_since: Instant::now(),
            born: Instant::now(),
            glide: None,
            trail: VecDeque::new(),
            caption: None,
            ripples: Vec::new(),
            marks: Vec::new(),
        }
    }

    fn set_phase(&mut self, phase: Phase) {
        if self.phase != phase {
            self.phase = phase;
            self.phase_since = Instant::now();
        }
    }

    pub fn apply(&mut self, event: &AgentEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AgentEvent::Started { .. } => {
                self.active = true;
                self.marks.clear();
                self.caption = None;
                self.phase = Phase::Acting;
            }
            AgentEvent::Status(s) if s == "Looking" => {
                self.set_phase(Phase::Looking);
                self.caption = None;
            }
            AgentEvent::Status(s) if s == "Thinking" => self.set_phase(Phase::Thinking),
            AgentEvent::Cursor { x, y, ms } => {
                let from = self.glide.as_ref().map_or((*x, *y), |g| g.position().0);
                self.glide = Some(Glide {
                    from,
                    to: (*x, *y),
                    start: Instant::now(),
                    ms: *ms,
                });
            }
            AgentEvent::Click { x, y } => self.ripples.push(((*x, *y), Instant::now())),
            AgentEvent::Action { label } => {
                self.set_phase(Phase::Acting);
                self.caption = Some(truncate(label, 44));
            }
            AgentEvent::Point { x, y, label } => self.marks.push(Mark {
                at: (*x, *y),
                label: label.clone().into(),
                since: Instant::now(),
            }),
            AgentEvent::Finished { .. } => {
                self.active = false;
                self.caption = None;
                self.glide = None;
                self.trail.clear();
            }
            _ => return,
        }
        cx.notify();
    }
}

fn dot(x: Pixels, y: Pixels, r: f32, color: Hsla) -> gpui::Div {
    div()
        .absolute()
        .left(x - px(r))
        .top(y - px(r))
        .size(px(2. * r))
        .rounded_full()
        .bg(color)
}

fn ring(x: Pixels, y: Pixels, r: f32, color: Hsla) -> gpui::Div {
    div()
        .absolute()
        .left(x - px(r))
        .top(y - px(r))
        .size(px(2. * r))
        .rounded_full()
        .border_2()
        .border_color(color)
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.bounds();
        let origin = bounds.origin;
        let local = |(x, y): (f64, f64)| -> (Pixels, Pixels) {
            (px(x as f32) - origin.x, px(y as f32) - origin.y)
        };
        let clock = self.born.elapsed().as_secs_f64();
        let mut root = div().size_full().relative();

        if self.active {
            // Breathing edge glow: slow and soft while thinking, steady otherwise.
            let glow = match self.phase {
                Phase::Thinking => 0.28 + 0.27 * (0.5 + 0.5 * (clock * TAU / 1.6).sin() as f32),
                _ => 0.5,
            };
            root = root
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(12.))
                        .border_4()
                        .border_color(accent(glow)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .right(px(4.))
                        .bottom(px(4.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(accent(glow * 0.5)),
                );

            // Scan line: the agent taking a fresh look at the screen.
            let since = self.phase_since.elapsed();
            if self.phase == Phase::Looking && since < SCAN {
                let t = since.as_secs_f32() / SCAN.as_secs_f32();
                let e = 1.0 - (1.0 - t).powi(2);
                let y = bounds.size.height * e;
                let fade = 1.0 - t * 0.6;
                root = root
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .w_full()
                            .top(y - px(90.))
                            .h(px(90.))
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(accent(0.0), 0.),
                                linear_color_stop(accent(0.16 * fade), 1.),
                            )),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .w_full()
                            .top(y)
                            .h(px(2.))
                            .bg(accent(0.85 * fade)),
                    );
            }
        }

        // Click feedback: two expanding rings and a burst of sparks.
        self.ripples.retain(|(_, start)| start.elapsed() < RIPPLE);
        for (at, start) in &self.ripples {
            let (x, y) = local(*at);
            let t = start.elapsed().as_secs_f32() / RIPPLE.as_secs_f32();
            let e = 1.0 - (1.0 - t).powi(3);
            root = root.child(ring(x, y, 6.0 + 30.0 * e, accent(1.0 - t)));
            let t2 = ((start.elapsed().as_secs_f32() - 0.12) / RIPPLE.as_secs_f32()).max(0.0);
            if t2 > 0.0 {
                root = root.child(ring(
                    x,
                    y,
                    4.0 + 18.0 * t2,
                    hsla(0.0, 0.0, 1.0, 0.7 * (1.0 - t2)),
                ));
            }
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0 + 0.4;
                let d = 8.0 + 30.0 * e;
                let (sx, sy) = (x + px(a.cos() * d), y + px(a.sin() * d));
                root = root.child(dot(
                    sx,
                    sy,
                    2.4 * (1.0 - t) + 0.4,
                    hsla(0.13 + 0.57 * (k % 2) as f32, 1.0, 0.75, 1.0 - t),
                ));
            }
        }

        self.marks.retain(|m| m.since.elapsed() < MARK_LIFETIME);
        for mark in &self.marks {
            let (x, y) = local(mark.at);
            let pulse = 0.5 + 0.5 * (clock * TAU / 1.4).sin() as f32;
            root = root
                .child(
                    ring(x, y, 26.0 + 4.0 * pulse, hsla(0.13, 1.0, 0.6, 0.95))
                        .bg(hsla(0.13, 1.0, 0.6, 0.10)),
                )
                .when(!mark.label.is_empty(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(x + px(36.))
                            .top(y - px(14.))
                            .px_3()
                            .py_1()
                            .rounded(px(8.))
                            .bg(rgba(0x111118ee))
                            .text_color(rgba(0xffffffff))
                            .text_sm()
                            .whitespace_nowrap()
                            .child(mark.label.clone()),
                    )
                });
        }

        if self.active
            && let Some(glide) = &self.glide
        {
            let (at, moving) = glide.position();
            let now = Instant::now();
            if moving
                && self
                    .trail
                    .back()
                    .is_none_or(|(p, _)| (p.0 - at.0).hypot(p.1 - at.1) > 1.5)
            {
                self.trail.push_back((at, now));
            }
            while self.trail.front().is_some_and(|(_, t)| t.elapsed() > TRAIL) {
                self.trail.pop_front();
            }

            // Comet trail behind the moving cursor.
            for (p, t) in &self.trail {
                let age = t.elapsed().as_secs_f32() / TRAIL.as_secs_f32();
                let (x, y) = local(*p);
                root = root.child(dot(
                    x,
                    y,
                    1.5 + 6.5 * (1.0 - age),
                    accent(0.42 * (1.0 - age)),
                ));
            }

            let (x, y) = local(at);
            // Sparks orbiting the cursor while the model thinks.
            if self.phase == Phase::Thinking {
                let (cx, cy) = (x + px(12.), y + px(16.));
                for k in 0..3 {
                    let a = clock * TAU * 0.9 + k as f64 * TAU / 3.0;
                    let (ox, oy) = (
                        cx + px((a.cos() * 26.0) as f32),
                        cy + px((a.sin() * 26.0) as f32),
                    );
                    root = root.child(dot(
                        ox,
                        oy,
                        3.0,
                        hsla(0.70 + 0.05 * k as f32, 1.0, 0.8, 0.95),
                    ));
                }
            }

            root = root.child(
                div()
                    .absolute()
                    .left(x - px(CURSOR_TIP))
                    .top(y - px(CURSOR_TIP))
                    .w(px(CURSOR_SIZE.0))
                    .h(px(CURSOR_SIZE.1))
                    .child(img(CURSOR.clone()).size_full()),
            );
            let caption = match (&self.caption, self.phase) {
                (_, Phase::Thinking) => "Thinking…".to_string(),
                (_, Phase::Looking) => "Looking…".to_string(),
                (Some(c), _) => c.clone(),
                (None, _) => "Letmedive".to_string(),
            };
            root = root.child(
                div()
                    .absolute()
                    .left(x + px(28.))
                    .top(y + px(36.))
                    .px_2()
                    .py(px(3.))
                    .rounded(px(7.))
                    .bg(rgba(0x16141fe8))
                    .border_1()
                    .border_color(accent(0.6))
                    .text_color(rgba(0xf4f2ffff))
                    .text_xs()
                    .whitespace_nowrap()
                    .child(caption),
            );
        }

        if self.active || !self.ripples.is_empty() || !self.marks.is_empty() {
            window.request_animation_frame();
        }
        root
    }
}
