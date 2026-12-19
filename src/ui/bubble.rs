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

/// How long a bubble stays up.
pub const LIFETIME: std::time::Duration = std::time::Duration::from_secs(12);

const MARGIN: f32 = 8.0;
/// The agent's own messages: one line of 18 pt text.
const HEIGHT: f32 = 56.0;
const TEXT: f32 = 18.0;
/// A result caption: as wide as the command bar, up to two lines of 13 pt.
const CAPTION_WIDTH: f32 = 360.0;
const CAPTION_TEXT: f32 = 13.0;
const CAPTION_LINE: f32 = 17.0;

pub struct Bubble {
    text: SharedString,
    caption: bool,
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
    let (width, height) = if caption {
        // About 6.8 points a character at 13 points; 290 points of text fit
        // on a line, so longer results take a second one.
        let lines = if chars * 6.8 > 290.0 { 2.0 } else { 1.0 };
        (CAPTION_WIDTH, 2. * MARGIN + 20. + CAPTION_LINE * lines)
    } else {
        // About 9.4 points a character at 18 points, plus padding and ×.
        ((chars.min(70.) * 9.4 + 84.0).clamp(110.0, 640.0), HEIGHT)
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
        text: crate::agent::llm::truncate(text, if caption { 110 } else { 70 }).into(),
        caption,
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
                .line_clamp(2)
                .text_ellipsis()
        } else {
            text.whitespace_nowrap().text_size(px(TEXT))
        };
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
