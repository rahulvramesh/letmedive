//! What the agent draws on screen to show or teach: circles, arrows, boxes,
//! underlines, and sticky notes. Strokes look hand drawn (a circle overshoots
//! its start, an arrow's shaft bends a little), draw themselves in over
//! [`DRAW_MS`] while the agent's cursor traces the tip, and carry a white
//! halo so they read on any background. They stay until cleared.

use std::f64::consts::{PI, TAU};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Hsla, PathBuilder, Pixels, Point, Rgba, canvas, div, hsla, point, prelude::*, px,
};

use crate::agent::DRAW_MS;
use crate::agent::tools::Shape;

type Pt = (f64, f64);

pub struct Drawing {
    pub id: usize,
    shape: Shape,
    color: Hsla,
    /// True when the agent picked the color; a note is yellow otherwise.
    custom_color: bool,
    text: String,
    born: Instant,
}

const STROKE: f32 = 4.0;
const HALO: f32 = 8.0;
const NOTE_MIN_W: f64 = 130.0;
const NOTE_MAX_W: f64 = 260.0;
const NOTE_CHAR_W: f64 = 7.4;
const NOTE_LINE_H: f64 = 19.0;
const NOTE_PAD: f64 = 14.0;

impl Drawing {
    pub fn new(id: usize, shape: Shape, color: Option<&str>, text: &str) -> Self {
        let custom = color.and_then(parse_color);
        Drawing {
            id,
            shape,
            color: custom.unwrap_or_else(|| parse_color("#ff3b30").unwrap()),
            custom_color: custom.is_some(),
            text: text.trim().to_string(),
            born: Instant::now(),
        }
    }

    /// Still drawing itself in.
    pub fn animating(&self) -> bool {
        self.born.elapsed() < Duration::from_millis(DRAW_MS)
    }

    fn progress(&self) -> f64 {
        let t = (self.born.elapsed().as_secs_f64() * 1000.0 / DRAW_MS as f64).min(1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// The pen's position while drawing in, for the agent's cursor.
    pub fn tip(&self) -> Option<Pt> {
        if !self.animating() {
            return None;
        }
        match self.shape {
            Shape::Note { at } => Some(at),
            _ => self.visible().1,
        }
    }

    /// Every stroke, in global screen points.
    fn strokes(&self) -> Vec<Vec<Pt>> {
        match self.shape {
            Shape::Circle { at, size: r } => {
                // Starts upper left and overshoots, like a circle drawn by hand.
                let n = 72;
                let seed = self.id as f64;
                let circle = (0..=n)
                    .map(|i| {
                        let t = i as f64 / n as f64;
                        let a = -1.9 + (TAU + 0.5) * t;
                        let rr = r * (1.0 + 0.035 * (3.0 * a + seed).sin()) * (1.0 + 0.07 * t);
                        (at.0 + rr * 1.06 * a.cos(), at.1 + rr * 0.94 * a.sin())
                    })
                    .collect();
                vec![circle]
            }
            Shape::Box { from, to } => {
                let (x0, x1) = (from.0.min(to.0), from.0.max(to.0));
                let (y0, y1) = (from.1.min(to.1), from.1.max(to.1));
                vec![vec![
                    (x0, y0),
                    (x1, y0),
                    (x1, y1),
                    (x0, y1),
                    (x0, y0),
                    (x0 + 14f64.min((x1 - x0) / 3.0), y0),
                ]]
            }
            Shape::Underline { from, to } => vec![
                (0..=24)
                    .map(|i| {
                        let t = i as f64 / 24.0;
                        (
                            from.0 + (to.0 - from.0) * t,
                            from.1 + (to.1 - from.1) * t + 3.0 * (PI * t).sin(),
                        )
                    })
                    .collect(),
            ],
            Shape::Arrow { from, to } => {
                // The shaft bends slightly; the head follows its last stretch.
                let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                let c = (from.0 + dx / 2.0 + dy * 0.12, from.1 + dy / 2.0 - dx * 0.12);
                let shaft: Vec<Pt> = (0..=24)
                    .map(|i| {
                        let t = i as f64 / 24.0;
                        let u = 1.0 - t;
                        (
                            u * u * from.0 + 2.0 * u * t * c.0 + t * t * to.0,
                            u * u * from.1 + 2.0 * u * t * c.1 + t * t * to.1,
                        )
                    })
                    .collect();
                let before = shaft[21];
                let a = (to.1 - before.1).atan2(to.0 - before.0);
                let head = |da: f64| {
                    let b = a + PI + da;
                    (to.0 + 17.0 * b.cos(), to.1 + 17.0 * b.sin())
                };
                vec![shaft, vec![head(-0.5), to, head(0.5)]]
            }
            Shape::Note { .. } => Vec::new(),
        }
    }

    /// The strokes drawn so far, and where the pen is.
    fn visible(&self) -> (Vec<Vec<Pt>>, Option<Pt>) {
        let strokes = self.strokes();
        let length = |s: &[Pt]| {
            s.windows(2)
                .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                .sum::<f64>()
        };
        let total: f64 = strokes.iter().map(|s| length(s)).sum();
        let mut left = total * self.progress();
        let mut out = Vec::new();
        let mut tip = None;
        for s in strokes {
            if left <= 0.0 {
                break;
            }
            let mut cut = vec![s[0]];
            for w in s.windows(2) {
                let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                if d >= left {
                    let t = left / d.max(1e-6);
                    cut.push((
                        w[0].0 + (w[1].0 - w[0].0) * t,
                        w[0].1 + (w[1].1 - w[0].1) * t,
                    ));
                    left = 0.0;
                    break;
                }
                left -= d;
                cut.push(w[1]);
            }
            tip = cut.last().copied();
            out.push(cut);
        }
        (out, tip)
    }

    fn note_size(&self) -> (f64, f64) {
        let chars = self.text.chars().count() as f64;
        let w = (chars * NOTE_CHAR_W + 2.0 * NOTE_PAD).clamp(NOTE_MIN_W, NOTE_MAX_W);
        let lines = (chars * NOTE_CHAR_W / (w - 2.0 * NOTE_PAD)).ceil().max(1.0);
        (w, lines * NOTE_LINE_H + 2.0 * NOTE_PAD - 4.0)
    }

    /// The area the drawing covers, in global points: left, top, right, bottom.
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        match self.shape {
            Shape::Circle { at, size: r } => {
                let r = r * 1.14;
                (at.0 - r, at.1 - r, at.0 + r, at.1 + r)
            }
            Shape::Box { from: a, to: b }
            | Shape::Arrow { from: a, to: b }
            | Shape::Underline { from: a, to: b } => (
                a.0.min(b.0) - 6.0,
                a.1.min(b.1) - 6.0,
                a.0.max(b.0) + 6.0,
                a.1.max(b.1) + 6.0,
            ),
            Shape::Note { at } => {
                let (w, h) = self.note_size();
                (
                    at.0 - w / 2.0,
                    at.1 - h / 2.0,
                    at.0 + w / 2.0,
                    at.1 + h / 2.0,
                )
            }
        }
    }

    /// Where a shape's label goes: beside the circle, the box's top right,
    /// the arrow's tail, or the underline's end.
    fn label_at(&self) -> Pt {
        match self.shape {
            Shape::Circle { at, size } => (at.0 + size * 1.15 + 8.0, at.1 - 14.0),
            Shape::Box { from, to } => (from.0.max(to.0) + 8.0, from.1.min(to.1)),
            Shape::Arrow { from, to } => {
                // Past the tail, away from the head.
                let a = (from.1 - to.1).atan2(from.0 - to.0);
                (from.0 + 10.0 * a.cos() - 4.0, from.1 + 10.0 * a.sin() - 4.0)
            }
            Shape::Underline { to, .. } => (to.0 + 8.0, to.1 - 13.0),
            Shape::Note { at } => at,
        }
    }
}

/// All strokes as one canvas, halos first so no halo covers another stroke.
pub fn strokes(drawings: &[Drawing], origin: Point<Pixels>) -> impl IntoElement {
    let local = |(x, y): Pt| point(px(x as f32) - origin.x, px(y as f32) - origin.y);
    let lines: Vec<(Vec<Point<Pixels>>, Hsla)> = drawings
        .iter()
        .flat_map(|d| {
            d.visible()
                .0
                .into_iter()
                .filter(|s| s.len() > 1)
                .map(|s| (s.into_iter().map(local).collect(), d.color))
                .collect::<Vec<_>>()
        })
        .collect();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            for (width, halo) in [(HALO, true), (STROKE, false)] {
                for (pts, color) in &lines {
                    let mut path = PathBuilder::stroke(px(width));
                    path.add_polygon(pts, false);
                    if let Ok(path) = path.build() {
                        let paint = if halo { hsla(0., 0., 1., 0.8) } else { *color };
                        window.paint_path(path, paint);
                    }
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Notes and shape labels. Labels that would run off the screen (`size`,
/// the overlay's size) move back onto it.
pub fn texts(
    drawings: &[Drawing],
    origin: Point<Pixels>,
    size: gpui::Size<Pixels>,
) -> Vec<AnyElement> {
    drawings
        .iter()
        .filter(|d| !d.text.is_empty())
        .map(|d| {
            let fade = d.progress() as f32;
            if let Shape::Note { .. } = d.shape {
                let (l, t, r, _) = d.bounds();
                let (bg, fg) = if d.custom_color {
                    (d.color, contrast(d.color))
                } else {
                    (hsla(0.13, 0.95, 0.75, 1.), hsla(0.1, 0.4, 0.12, 1.))
                };
                div()
                    .absolute()
                    .left(px(l as f32) - origin.x)
                    .top(px(t as f32) - origin.y)
                    .w(px((r - l) as f32))
                    .px(px(NOTE_PAD as f32))
                    .py(px(NOTE_PAD as f32 - 2.))
                    .rounded(px(6.))
                    .bg(bg)
                    .shadow_lg()
                    .opacity(fade)
                    .text_size(px(13.5))
                    .line_height(px(NOTE_LINE_H as f32))
                    .text_color(fg)
                    .child(d.text.clone())
                    .into_any_element()
            } else {
                let (x, y) = d.label_at();
                // About 8 points a character at this size, plus padding.
                let width = d.text.chars().count() as f32 * 8.0 + 24.0;
                let left = (px(x as f32) - origin.x)
                    .min(size.width - px(width + 6.))
                    .max(px(6.));
                let top = (px(y as f32) - origin.y)
                    .min(size.height - px(32.))
                    .max(px(28.));
                div()
                    .absolute()
                    .left(left)
                    .top(top)
                    .px_2()
                    .py(px(3.))
                    .rounded(px(7.))
                    .bg(d.color)
                    .border_1()
                    .border_color(hsla(0., 0., 1., 0.8))
                    .opacity(fade)
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(contrast(d.color))
                    .whitespace_nowrap()
                    .child(d.text.clone())
                    .into_any_element()
            }
        })
        .collect()
}

/// Black or white, whichever reads better on `bg`.
pub fn contrast(bg: Hsla) -> Hsla {
    let c: Rgba = bg.into();
    let luma = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    if luma > 0.6 {
        hsla(0., 0., 0.08, 1.)
    } else {
        hsla(0., 0., 1., 1.)
    }
}

/// A CSS color name or #rgb / #rrggbb / #rrggbbaa.
pub fn parse_color(s: &str) -> Option<Hsla> {
    let s = s.trim().to_lowercase();
    let hex = match s.as_str() {
        "red" => "ff3b30",
        "orange" => "ff9500",
        "yellow" => "ffd60a",
        "green" => "34c759",
        "mint" | "teal" => "00c7be",
        "cyan" => "32ade6",
        "blue" => "007aff",
        "navy" => "1e3a8a",
        "indigo" => "5856d6",
        "purple" | "violet" => "af52de",
        "pink" => "ff2d55",
        "magenta" => "ff00ff",
        "brown" => "a2845e",
        "gray" | "grey" => "8e8e93",
        "black" => "000000",
        "white" => "ffffff",
        other => other.trim_start_matches('#'),
    };
    let hex: String = if hex.len() == 3 {
        hex.chars().flat_map(|c| [c, c]).collect()
    } else {
        hex.to_string()
    };
    if !(hex.len() == 6 || hex.len() == 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| {
        u8::from_str_radix(&hex[i..i + 2], 16)
            .ok()
            .map(|b| b as f32 / 255.0)
    };
    Some(
        Rgba {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { 1.0 },
        }
        .into(),
    )
}

/// The × that removes one drawing. A tiny window of its own at the drawing's
/// upper-left corner, since the overlay ignores the mouse; the UI shows it
/// only while the pointer is over the drawing.
pub struct Closer {
    id: usize,
    msgs: async_channel::Sender<super::Msg>,
}

pub const CLOSER_SIZE: f32 = 26.0;

pub fn open_closer(
    cx: &mut gpui::App,
    drawing: &Drawing,
    msgs: async_channel::Sender<super::Msg>,
) -> Option<gpui::Task<anyhow::Result<gpui::WindowHandle<Closer>>>> {
    let (l, t, _, _) = drawing.bounds();
    let half = CLOSER_SIZE as f64 / 2.0;
    let closer = Closer {
        id: drawing.id,
        msgs,
    };
    super::bubble::popup(
        cx,
        (px((l - half) as f32), px((t - half) as f32)),
        (px(CLOSER_SIZE), px(CLOSER_SIZE)),
        move |_, cx| cx.new(|_| closer),
    )
}

impl gpui::Render for Closer {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("erase")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(hsla(0., 0., 0.1, 0.92))
            .border_1()
            .border_color(hsla(0., 0., 1., 0.85))
            .hover(|d| d.bg(hsla(0.0, 0.8, 0.5, 1.)))
            .cursor_pointer()
            .text_size(px(15.))
            .text_color(hsla(0., 0., 1., 1.))
            .on_click(cx.listener(|this, _, _, _| {
                let _ = this.msgs.try_send(super::Msg::Erase(this.id));
            }))
            .child("×")
    }
}
