//! A message from the agent, written large on the screen where the model
//! chose. It sits in its own small window so its close button can be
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

const HEIGHT: f32 = 76.0;
const MARGIN: f32 = 10.0;

pub struct Bubble {
    text: SharedString,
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

/// Opens a bubble centered on (x, y) in global screen points, kept on screen.
pub fn open(
    cx: &mut App,
    x: f64,
    y: f64,
    text: &str,
    light: bool,
    background: Option<&str>,
    text_color: Option<&str>,
) -> Option<Task<anyhow::Result<WindowHandle<Bubble>>>> {
    let screen = cx.primary_display()?.bounds();
    let chars = text.chars().count().min(70) as f32;
    // About 12.5 points a character at 24 points, plus padding and ×.
    let width = (chars * 12.5 + 112.0).clamp(150.0, 900.0);
    let (w, h) = (px(width), px(HEIGHT));
    let left = (px(x as f32) - w / 2.)
        .max(screen.origin.x + px(8.))
        .min(screen.origin.x + screen.size.width - w - px(8.));
    let top = (px(y as f32) - h / 2.)
        .max(screen.origin.y + px(30.))
        .min(screen.origin.y + screen.size.height - h - px(8.));
    let bubble = Bubble {
        text: crate::agent::llm::truncate(text, 70).into(),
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
            .size(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(16.))
            .text_color(fg.opacity(0.55))
            .hover(move |d| d.bg(fg.opacity(0.12)).text_color(fg))
            .on_click(cx.listener(|_, _, window, _| window.remove_window()))
            .child("×");
        div().size_full().p(px(MARGIN)).child(
            div()
                .size_full()
                .pl(px(26.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap_3()
                .rounded_full()
                .bg(bg)
                .border_1()
                .border_color(edge)
                .shadow_lg()
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(24.))
                        .text_color(fg)
                        .child(self.text.clone()),
                )
                .child(close),
        )
    }
}
