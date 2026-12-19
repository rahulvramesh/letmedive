//! Custom instructions: a card above the command bar that lists what the
//! person told Letmedive to always do ("Use Apple Mail for email"), one row
//! each with a × to remove it, and a field to add one. The agent saves the
//! same list when the person states a preference out loud.

use gpui::{
    App, Context, Entity, Focusable as _, SharedString, Subscription, Task, Window, WindowHandle,
    div, hsla, prelude::*, px, rgba,
};

use super::Msg;
use super::bubble::popup;
use super::text_input::{Submitted, TextInput};
use crate::agent::settings;

pub const WIDTH: f32 = 600.0;
const HEADER: f32 = 58.0;
const ROW: f32 = 34.0;
const FIELD: f32 = 56.0;
/// Rows shown before the list scrolls.
const MAX_ROWS: usize = 6;

pub struct Instructions {
    items: Vec<String>,
    input: Entity<TextInput>,
    msgs: async_channel::Sender<Msg>,
    _submit: Subscription,
}

/// The card's height for this many instructions, margin included.
pub fn height(count: usize) -> f32 {
    16.0 + HEADER + ROW * count.clamp(1, MAX_ROWS) as f32 + FIELD
}

fn saved() -> Vec<String> {
    settings::load()
        .instructions
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '•']).trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Opens the card centered horizontally on `x`, its bottom edge at `bottom`.
pub fn open(
    cx: &mut App,
    x: f64,
    bottom: f64,
    msgs: async_channel::Sender<Msg>,
) -> Option<Task<anyhow::Result<WindowHandle<Instructions>>>> {
    let items = saved();
    let h = height(items.len());
    popup(
        cx,
        (px(x as f32 - WIDTH / 2.), px(bottom as f32 - h)),
        (px(WIDTH), px(h)),
        move |window, cx| {
            cx.new(|cx| {
                let input =
                    cx.new(|cx| TextInput::new("Add an instruction, then press Return", cx));
                let submit = cx.subscribe_in(
                    &input,
                    window,
                    |this: &mut Instructions, _, event: &Submitted, _, cx| {
                        this.items.push(event.0.clone());
                        this.save(cx);
                    },
                );
                Instructions {
                    items,
                    input,
                    msgs,
                    _submit: submit,
                }
            })
        },
    )
}

impl Instructions {
    /// Put the cursor in the field.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        window.focus(&self.input.focus_handle(cx), cx);
    }

    /// Re-read the list, after the agent changed it.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let items = saved();
        if items != self.items {
            self.items = items;
            let _ = self
                .msgs
                .try_send(Msg::InstructionsResized(self.items.len()));
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let mut s = settings::load();
        s.instructions = self.items.join("\n");
        if let Err(e) = settings::save(&s) {
            log::warn!("saving instructions: {e:#}");
        }
        let _ = self
            .msgs
            .try_send(Msg::InstructionsResized(self.items.len()));
        cx.notify();
    }

    fn row(&self, k: usize, text: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(("instruction", k))
            .group("row")
            .h(px(ROW))
            .flex_none()
            .px(px(10.))
            .gap_2()
            .flex()
            .items_center()
            .rounded(px(10.))
            .hover(|d| d.bg(rgba(0xffffff0d)))
            .child(div().size(px(5.)).flex_none().rounded_full().bg(accent()))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(hsla(0., 0., 1., 0.92))
                    .child(SharedString::from(text.to_string())),
            )
            .child(
                div()
                    .id(("remove", k))
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(hsla(0., 0., 1., 0.35))
                    .group_hover("row", |d| d.text_color(hsla(0., 0., 1., 0.7)))
                    .hover(|d| d.bg(rgba(0xffffff1f)).text_color(hsla(0., 0., 1., 1.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if k < this.items.len() {
                            this.items.remove(k);
                            this.save(cx);
                        }
                    }))
                    .child("×"),
            )
    }
}

fn accent() -> gpui::Hsla {
    hsla(0.70, 0.95, 0.78, 1.)
}

impl Render for Instructions {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .items
            .clone()
            .iter()
            .enumerate()
            .map(|(k, t)| self.row(k, t, cx).into_any_element())
            .collect();
        let list = if rows.is_empty() {
            div()
                .h(px(ROW))
                .px(px(10.))
                .flex()
                .items_center()
                .text_color(hsla(0., 0., 1., 0.45))
                .child("None yet. Add one below, or just say \u{201c}always use Chrome\u{201d}.")
                .into_any_element()
        } else {
            div()
                .id("rows")
                .max_h(px(ROW * MAX_ROWS as f32))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element()
        };
        let header = div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_color(hsla(0., 0., 1., 0.95))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Custom instructions"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(hsla(0., 0., 1., 0.5))
                            .child("Letmedive follows these in every task"),
                    ),
            )
            .child(
                div()
                    .id("close")
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(hsla(0., 0., 1., 0.6))
                    .hover(|d| d.bg(rgba(0xffffff1f)).text_color(hsla(0., 0., 1., 1.)))
                    .on_click(cx.listener(|this, _, _, _| {
                        let _ = this.msgs.try_send(Msg::Instructions);
                    }))
                    .child("×"),
            );
        let field = div().h(px(FIELD)).flex_none().pt(px(8.)).pb(px(6.)).child(
            div()
                .size_full()
                .px(px(14.))
                .flex()
                .items_center()
                .rounded_full()
                .bg(rgba(0xffffff12))
                .border_1()
                .border_color(hsla(0., 0., 1., 0.12))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .text_size(px(16.))
                        .child(self.input.clone()),
                ),
        );
        div().size_full().p(px(8.)).child(
            div()
                .size_full()
                .px(px(10.))
                .flex()
                .flex_col()
                .rounded(px(22.))
                .bg(rgba(0x262628f7))
                .border_1()
                .border_color(hsla(0., 0., 1., 0.16))
                .shadow_lg()
                .text_size(px(15.))
                .child(header)
                .child(div().flex_1().child(list))
                .child(field),
        )
    }
}
