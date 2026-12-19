//! The card below the command bar that offers a new version: Later or
//! Update. Updating shows the download's progress, then Letmedive reopens
//! as the new version. If something fails, it says why and links the
//! release page.

use gpui::{
    App, Context, SharedString, Task, Window, WindowHandle, div, hsla, prelude::*, px, relative,
    rgba,
};

use super::Msg;
use super::bubble::popup;
use crate::update::{Release, VERSION};

const SIZE: (f32, f32) = (360.0, 68.0);

pub enum State {
    Offer,
    /// Downloading, 0 to 1; then checking and installing at 1.
    Progress(f32),
    Failed(String),
}

pub struct Update {
    release: Release,
    pub state: State,
    msgs: async_channel::Sender<Msg>,
}

/// Opens the card centered horizontally on `x`, its top edge at `top`.
pub fn open(
    cx: &mut App,
    x: f64,
    top: f64,
    release: Release,
    state: State,
    msgs: async_channel::Sender<Msg>,
) -> Option<Task<anyhow::Result<WindowHandle<Update>>>> {
    popup(
        cx,
        (px(x as f32 - SIZE.0 / 2.), px(top as f32)),
        (px(SIZE.0), px(SIZE.1)),
        move |_, cx| {
            cx.new(|_| Update {
                release,
                state,
                msgs,
            })
        },
    )
}

fn accent() -> gpui::Hsla {
    hsla(0.70, 0.95, 0.78, 1.)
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
        .px(px(10.))
        .py(px(4.))
        .rounded_full()
        .bg(bg)
        .hover(move |d| d.bg(hover))
        .cursor_pointer()
        .text_xs()
        .text_color(fg)
        .child(label)
}

impl Render for Update {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, detail): (SharedString, SharedString) = match &self.state {
            State::Offer => (
                "Update available".into(),
                format!("{} · you have {VERSION}", self.release.version).into(),
            ),
            State::Progress(p) if *p < 1.0 => (
                format!("Downloading {}…", self.release.version).into(),
                format!("{}%", (p * 100.0).round() as u32).into(),
            ),
            State::Progress(_) => (
                "Installing…".into(),
                "Letmedive reopens in a moment.".into(),
            ),
            State::Failed(e) => ("Couldn't update".into(), e.clone().into()),
        };
        let icon = div()
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(accent().opacity(0.22))
            .text_color(accent())
            .text_size(px(15.))
            .child(if matches!(self.state, State::Failed(_)) {
                "!"
            } else {
                "↓"
            });
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(hsla(0., 0., 1., 0.95))
                    .child(title),
            )
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(hsla(0., 0., 1., 0.55))
                    .child(detail),
            );
        let buttons = match &self.state {
            State::Offer => Some(
                div()
                    .flex()
                    .gap_2()
                    .child(button("later", "Later", false).on_click(cx.listener(
                        |this, _, _, _| {
                            let _ = this.msgs.try_send(Msg::UpdateLater);
                        },
                    )))
                    .child(button("update", "Update", true).on_click(cx.listener(
                        |this, _, _, _| {
                            let _ = this.msgs.try_send(Msg::Update);
                        },
                    ))),
            ),
            State::Failed(_) => {
                let page = self.release.page.clone();
                Some(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("close", "Close", false).on_click(cx.listener(
                            |this, _, _, _| {
                                let _ = this.msgs.try_send(Msg::UpdateLater);
                            },
                        )))
                        .child(
                            button("page", "Release page", true)
                                .on_click(move |_, _, cx| cx.open_url(&page)),
                        ),
                )
            }
            State::Progress(_) => None,
        };
        let progress = match self.state {
            State::Progress(p) => Some(
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .h(px(3.))
                    .w(relative(p.clamp(0.02, 1.0)))
                    .bg(accent()),
            ),
            _ => None,
        };
        div().size_full().p(px(8.)).child(
            div()
                .size_full()
                .relative()
                .overflow_hidden()
                .px(px(10.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(16.))
                .text_size(px(13.))
                .bg(rgba(0x262628f7))
                .border_1()
                .border_color(accent().opacity(0.45))
                .shadow_lg()
                .child(icon)
                .child(text)
                .children(buttons)
                .children(progress),
        )
    }
}
