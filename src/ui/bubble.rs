//! A message from the agent, written on the screen where the model chose,
//! or a task's result as a small caption just below the command bar. It sits in its own small window so its close button can be
//! clicked through the click-through overlay. Dark on bright screens, light
//! on dark ones, or in the colors the person asked for. It goes away on the
//! next command, after a while, or with ×.

use gpui::{
    App, Bounds, Context, Entity, Hsla, Pixels, Render, SharedString, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, hsla,
    point, prelude::*, px, size,
};

use super::drawing::{contrast, parse_color};

/// How long a bubble stays up: 12 s, plus reading time for long text.
pub fn lifetime(text: &str) -> std::time::Duration {
    let extra = text.chars().count().saturating_sub(80) as u64 / 20;
    std::time::Duration::from_secs(12 + extra)
}

const MARGIN: f32 = 8.0;
/// The agent's own messages: 18 pt text, one line when it fits, wrapping to
/// at most [`MAX_LINES`] lines at the widest.
const TEXT: f32 = 18.0;
const LINE: f32 = 24.0;
const MAX_WIDTH: f32 = 640.0;
const MAX_LINES: usize = 4;
/// A result caption: as wide as the command bar, 13 pt, as many lines as
/// the result needs up to [`MAX_CAPTION_LINES`].
const CAPTION_WIDTH: f32 = 360.0;
const CAPTION_TEXT: f32 = 13.0;
const CAPTION_LINE: f32 = 17.0;
const MAX_CAPTION_LINES: usize = 8;

/// How many lines `text` takes when wrapped at whole words, `per_line`
/// characters to a line. Window sizes come from this, since GPUI lays text
/// out only after the window exists.
fn wrapped_lines(text: &str, per_line: usize) -> usize {
    let mut lines = 1;
    let mut used = 0;
    for word in text.split_whitespace() {
        let n = word.chars().count();
        if used > 0 && used + 1 + n > per_line {
            lines += 1;
            used = 0;
        }
        if used == 0 {
            // A word longer than a line breaks across lines.
            lines += (n - 1) / per_line;
            used = (n - 1) % per_line + 1;
        } else {
            used += 1 + n;
        }
    }
    lines
}

pub struct Bubble {
    text: SharedString,
    caption: bool,
    lines: usize,
    light: bool,
    background: Option<Hsla>,
    text_color: Option<Hsla>,
}

/// Opens a small borderless window at a global position, above other apps
/// and not taking focus.
pub fn popup<V: 'static + Render>(
    cx: &mut App,
    origin: (Pixels, Pixels),
    size_: (Pixels, Pixels),
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Option<Task<anyhow::Result<WindowHandle<V>>>> {
    let display = cx.primary_display()?;
    Some(cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(origin.0, origin.1),
                size(size_.0, size_.1),
            ))),
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: Some(display.id()),
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        build,
    ))
}

/// Opens a bubble centered on (x, y) in global screen points, kept on
/// screen. A `caption` is a task's result, shown small below the bar with
/// (x, y) as the middle of its top edge.
#[allow(clippy::too_many_arguments)]
pub fn open(
    cx: &mut App,
    x: f64,
    y: f64,
    text: &str,
    caption: bool,
    light: bool,
    background: Option<&str>,
    text_color: Option<&str>,
) -> Option<Task<anyhow::Result<WindowHandle<Bubble>>>> {
    let screen = cx.primary_display()?.bounds();
    let chars = text.chars().count() as f32;
    // Average widths, a little generous so a line never wraps unexpectedly:
    // about 7 points a character at 13 points and 9.8 at 18. The text gets
    // the window less padding, the gap, and the × button.
    let (width, lines, height) = if caption {
        let lines = wrapped_lines(text, ((CAPTION_WIDTH - 68.) / 7.0) as usize);
        let lines = lines.min(MAX_CAPTION_LINES);
        let height = 2. * MARGIN + 20. + CAPTION_LINE * lines as f32;
        (CAPTION_WIDTH, lines, height)
    } else {
        let width = (chars * 9.4 + 84.0).clamp(110.0, MAX_WIDTH);
        let lines = if width < MAX_WIDTH {
            1
        } else {
            wrapped_lines(text, ((MAX_WIDTH - 90.) / 9.8) as usize).min(MAX_LINES)
        };
        (width, lines, 2. * MARGIN + 16. + LINE * lines as f32)
    };
    let (w, h) = (px(width), px(height));
    let left = (px(x as f32) - w / 2.)
        .max(screen.origin.x + px(8.))
        .min(screen.origin.x + screen.size.width - w - px(8.));
    // A caption hangs from the bar, so (x, y) is its top edge.
    let top = (px(y as f32) - if caption { px(0.) } else { h / 2. })
        .max(screen.origin.y + px(30.))
        .min(screen.origin.y + screen.size.height - h - px(8.));
    let bubble = Bubble {
        text: text.to_string().into(),
        caption,
        lines,
        light,
        background: background.and_then(parse_color),
        text_color: text_color.and_then(parse_color),
    };
    popup(cx, (left, top), (w, h), move |_, cx| cx.new(|_| bubble))
}

impl Render for Bubble {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bg, fg, edge): (Hsla, Hsla, Hsla) = if self.light {
            (
                hsla(0., 0., 0.04, 0.96),
                hsla(0., 0., 1., 1.),
                hsla(0., 0., 1., 0.22),
            )
        } else {
            (
                hsla(0., 0., 1., 0.97),
                hsla(0., 0., 0.06, 1.),
                hsla(0., 0., 0., 0.18),
            )
        };
        // Colors the person asked for; text contrasts with the background
        // unless they chose that too.
        let bg = self.background.unwrap_or(bg);
        let fg = self.text_color.unwrap_or_else(|| {
            if self.background.is_some() {
                contrast(bg)
            } else {
                fg
            }
        });
        let close = div()
            .id("close")
            .size(px(if self.caption { 20. } else { 24. }))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(if self.caption { 13. } else { 15. }))
            .text_color(fg.opacity(0.55))
            .hover(move |d| d.bg(fg.opacity(0.12)).text_color(fg))
            .on_click(cx.listener(|_, _, window, _| window.remove_window()))
            .child("×");
        let text = div()
            .flex_1()
            .overflow_hidden()
            .text_color(fg)
            .child(self.text.clone());
        let text = if self.caption {
            text.text_size(px(CAPTION_TEXT))
                .line_height(px(CAPTION_LINE))
                .line_clamp(MAX_CAPTION_LINES)
        } else {
            text.text_size(px(TEXT))
                .line_height(px(LINE))
                .line_clamp(MAX_LINES)
        }
        // Only text past the line limit gets cut off.
        .text_ellipsis();
        div().size_full().p(px(MARGIN)).child(
            div()
                .size_full()
                .pl(px(if self.caption { 16. } else { 18. }))
                .pr(px(8.))
                .flex()
                .items_center()
                .gap_2()
                .map(|d| {
                    if self.caption {
                        d.rounded(px(16.))
                    } else if self.lines > 1 {
                        d.rounded(px(20.))
                    } else {
                        d.rounded_full()
                    }
                })
                .bg(bg)
                .border_1()
                .border_color(edge)
                .shadow_lg()
                .child(text)
                .child(close),
        )
    }
}
