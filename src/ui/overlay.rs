//! A transparent, click-through window over the whole screen that shows the
//! agent at work: Letmedive's own cursor gliding along an arc, a scan line
//! when it looks at the screen, ripples and a spark burst on clicks, a breathing glow around the
//! screen edge, labeled highlights for `point`, and the drawings from
//! `drawing.rs`, which stay after the task ends. ScreenCaptureKit leaves
//! the whole window out of the model's screenshots.

use std::f64::consts::TAU;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{
    Context, Hsla, Image, ImageFormat, Pixels, SharedString, Window, div, hsla, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgba,
};

use super::drawing::{self, Drawing};
use crate::agent::AgentEvent;
use crate::agent::llm::truncate;

const ACCENT_HUE: f32 = 0.70;

fn accent(alpha: f32) -> Hsla {
    hsla(ACCENT_HUE, 0.95, 0.72, alpha)
}

/// Letmedive's pointer, after Skydive's: a black dart with rounded corners,
/// a thin white rim, and a soft shadow. 56×56 px drawn at 28×28 points, so
/// on Retina screens every pixel lands on one screen pixel; the tip is 4
/// points in from the top-left.
static CURSOR: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../assets/cursor.png").to_vec(),
    ))
});
const CURSOR_SIZE: (f32, f32) = (28.0, 28.0);
const CURSOR_TIP: f32 = 4.0;

const RIPPLE: Duration = Duration::from_millis(560);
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
    caption: Option<String>,
    ripples: Vec<((f64, f64), Instant)>,
    pointed: Option<((f64, f64), Instant)>,
    marks: Vec<Mark>,
    pub drawings: Vec<Drawing>,
    /// The person has the mouse; the agent waits.
    paused: bool,
}

impl Overlay {
    pub fn new() -> Self {
        Overlay {
            active: false,
            phase: Phase::Looking,
            phase_since: Instant::now(),
            born: Instant::now(),
            glide: None,
            caption: None,
            ripples: Vec::new(),
            pointed: None,
            marks: Vec::new(),
            drawings: Vec::new(),
            paused: false,
        }
    }

    pub fn pointed(&mut self, at: (f64, f64), cx: &mut Context<Self>) {
        self.pointed = Some((at, Instant::now()));
        cx.notify();
    }

    /// Removes these drawings, or all drawings and highlights if empty.
    pub fn clear(&mut self, ids: &[usize]) {
        if ids.is_empty() {
            self.drawings.clear();
            self.marks.clear();
        } else {
            self.drawings.retain(|d| !ids.contains(&d.id));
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
            AgentEvent::Draw {
                id,
                shape,
                color,
                text,
            } => self
                .drawings
                .push(Drawing::new(*id, shape.clone(), color.as_deref(), text)),
            AgentEvent::Clear { ids } => self.clear(ids),
            AgentEvent::Paused(p) => self.paused = *p,
            AgentEvent::Finished { .. } => {
                self.active = false;
                self.paused = false;
                self.caption = None;
                self.glide = None;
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

        if let Some((at, since)) = self.pointed {
            let t = since.elapsed().as_secs_f32() / 1.4;
            if t < 1. {
                let (x, y) = local(at);
                let r = 17. + 10. * (1. - t * 5.).max(0.).powi(2);
                let alpha = ((1. - t) * 3.).min(1.);
                root = root
                    .child(ring(x, y, r + 1.5, hsla(0.72, 0.6, 0.15, alpha * 0.55)))
                    .child(ring(x, y, r, accent(alpha)).bg(accent(alpha * 0.1)));
                window.request_animation_frame();
            } else {
                self.pointed = None;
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

        if !self.drawings.is_empty() {
            root = root
                .child(drawing::strokes(&self.drawings, origin))
                .children(drawing::texts(&self.drawings, origin, bounds.size));
        }

        if self.active
            && let Some(glide) = &self.glide
        {
            // Only the pointer moves: no trail or sparks, so it stays as
            // crisp as a real one. While drawing, it holds the pen.
            let pen = self.drawings.iter().rev().find_map(Drawing::tip);
            let (x, y) = local(pen.unwrap_or_else(|| glide.position().0));
            root = root.child(
                div()
                    .absolute()
                    .left(x - px(CURSOR_TIP))
                    .top(y - px(CURSOR_TIP))
                    .w(px(CURSOR_SIZE.0))
                    .h(px(CURSOR_SIZE.1))
                    .when(self.paused, |d| d.opacity(0.35))
                    .child(img(CURSOR.clone()).size_full()),
            );
            let caption = match (&self.caption, self.phase) {
                _ if self.paused => "Paused while you use the Mac".to_string(),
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

        if self.active
            || !self.ripples.is_empty()
            || !self.marks.is_empty()
            || self.drawings.iter().any(Drawing::animating)
        {
            window.request_animation_frame();
        }
        root
    }
}
