//! The pause before something is sent, bought, or deleted: a card above the
//! command bar says what is about to happen, a bar runs down the seconds,
//! and Cancel stops the task while "Do it now" skips the wait.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, App, Context, SharedString, Task, Window, WindowHandle, div,
    hsla, prelude::*, px, relative, rgba,
};

use super::Msg;
use super::bubble::popup;

pub struct Review {
    action: SharedString,
    seconds: f64,
    started: Instant,
    msgs: async_channel::Sender<Msg>,
}

const SIZE: (f32, f32) = (560.0, 84.0);

/// Opens the card centered horizontally on `x`, its bottom edge at `bottom`.
pub fn open(
    cx: &mut App,
    x: f64,
    bottom: f64,
    action: &str,
    seconds: f64,
    msgs: async_channel::Sender<Msg>,
) -> Option<Task<anyhow::Result<WindowHandle<Review>>>> {
    let review = Review {
        action: crate::agent::llm::truncate(action, 60).into(),
        seconds,
        started: Instant::now(),
        msgs,
    };
    popup(
        cx,
        (px(x as f32 - SIZE.0 / 2.), px(bottom as f32 - SIZE.1)),
        (px(SIZE.0), px(SIZE.1)),
        move |_, cx| cx.new(|_| review),
    )
}

fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    let (bg, hover, fg) = if primary {
        (
            hsla(0., 0., 1., 0.95),
            hsla(0., 0., 1., 1.),
            hsla(0., 0., 0.08, 1.),
        )
    } else {
        (
            hsla(0., 0., 1., 0.10),
            hsla(0., 0., 1., 0.18),
            hsla(0., 0., 1., 0.95),
        )
    };
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py(px(6.))
        .rounded_full()
        .bg(bg)
        .hover(move |d| d.bg(hover))
        .cursor_pointer()
        .text_sm()
        .text_color(fg)
        .child(label)
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = (self.seconds - self.started.elapsed().as_secs_f64()).max(0.0);
        if left > 0.0 {
            window.request_animation_frame();
        }
        let ms = (self.seconds * 1000.0) as u64;
        let bar = div()
            .absolute()
            .left_0()
            .bottom_0()
            .h(px(3.))
            .bg(hsla(0.08, 1., 0.6, 1.))
            .with_animation(
                "countdown",
                Animation::new(Duration::from_millis(ms)),
                |d, t| d.w(relative(1.0 - t)),
            );
        div().size_full().p(px(8.)).child(
            div()
                .size_full()
                .relative()
                .overflow_hidden()
                .pl(px(14.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(18.))
                .bg(rgba(0x262628f7))
                .border_1()
                .border_color(hsla(0.08, 1., 0.6, 0.6))
                .shadow_lg()
                .child(
                    div()
                        .size(px(34.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(hsla(0.08, 1., 0.6, 1.))
                        .text_color(hsla(0., 0., 1., 1.))
                        .child(format!("{}", left.ceil() as u64)),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .text_color(hsla(0., 0., 1., 0.55))
                                .child("About to"),
                        )
                        .child(
                            div()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_color(hsla(0., 0., 1., 0.95))
                                .child(self.action.clone()),
                        ),
                )
                .child(
                    button("cancel", "Cancel", false).on_click(cx.listener(|this, _, _, _| {
                        let _ = this.msgs.try_send(Msg::CancelReview);
                    })),
                )
                .child(
                    button("go", "Do it now", true).on_click(cx.listener(|this, _, _, _| {
                        let _ = this.msgs.try_send(Msg::Approve);
                    })),
                )
                .child(bar),
        )
    }
}
