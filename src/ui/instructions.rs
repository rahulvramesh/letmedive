//! The settings card below the command bar, opened by its sliders button:
//! which model it uses (a row that opens the settings window), how fast the
//! agent moves, and the custom instructions the person told Letmedive to
//! always follow ("Use Apple Mail for email"), one row each with a × to
//! remove it and a field to add one. The agent saves the same settings when
//! the person states a preference out loud.

use gpui::{
    App, Context, Entity, Focusable as _, SharedString, Subscription, Task, Window, WindowHandle,
    div, hsla, prelude::*, px, rgba,
};

use super::Msg;
use super::bubble::popup;
use super::text_input::{Submitted, TextInput};
use crate::agent::settings::{self, Speed};

/// As wide as the command bar.
pub const WIDTH: f32 = 360.0;
const HEADER: f32 = 40.0;
/// The model row, which opens the settings window.
const MODEL: f32 = 36.0;
/// The speed steps: a label, the steps, and what the chosen one does.
const SPEED: f32 = 72.0;
const LABEL: f32 = 24.0;
const ROW: f32 = 30.0;
const FIELD: f32 = 44.0;

const SPEEDS: [(Speed, &str, &str); 3] = [
    (
        Speed::Deliberate,
        "Deliberate",
        "Slow moves, 6 s to cancel a send",
    ),
    (
        Speed::Balanced,
        "Balanced",
        "Normal pace, 4 s to cancel a send",
    ),
    (Speed::Fast, "Fast", "Quickest moves, 3 s to cancel a send"),
];
/// Rows shown before the list scrolls.
const MAX_ROWS: usize = 6;

pub struct Instructions {
    items: Vec<String>,
    /// A newer version on offer.
    update: Option<String>,
    input: Entity<TextInput>,
    msgs: async_channel::Sender<Msg>,
    _submit: Subscription,
}

/// The card's height for this many instructions, margin included.
pub fn height(count: usize) -> f32 {
    16.0 + HEADER + MODEL + SPEED + LABEL + ROW * count.clamp(1, MAX_ROWS) as f32 + FIELD
}

fn saved() -> Vec<String> {
    settings::load()
        .instructions
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '•']).trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Opens the card centered horizontally on `x`, its top edge at `top`.
pub fn open(
    cx: &mut App,
    x: f64,
    top: f64,
    update: Option<String>,
    msgs: async_channel::Sender<Msg>,
) -> Option<Task<anyhow::Result<WindowHandle<Instructions>>>> {
    let items = saved();
    let h = height(items.len());
    popup(
        cx,
        (px(x as f32 - WIDTH / 2.), px(top as f32)),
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
                    update,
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

    /// Re-read the settings, after the agent changed them.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let items = saved();
        if items != self.items {
            self.items = items;
            let _ = self
                .msgs
                .try_send(Msg::InstructionsResized(self.items.len()));
        }
        cx.notify();
    }

    /// Deliberate, Balanced, or Fast. A click saves it; the agent reads the
    /// speed on every move, so it applies mid-task too.
    fn speed(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = settings::speed();
        let steps = SPEEDS.iter().enumerate().map(|(k, &(speed, name, _))| {
            div()
                .id(("speed", k))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .map(|d| {
                    if speed == current {
                        d.bg(accent().opacity(0.24)).text_color(accent())
                    } else {
                        d.text_color(hsla(0., 0., 1., 0.55))
                            .hover(|d| d.bg(rgba(0xffffff14)).text_color(hsla(0., 0., 1., 0.9)))
                    }
                })
                .on_click(cx.listener(move |_, _, _, cx| {
                    let mut saved = settings::load();
                    saved.action_speed = speed;
                    if let Err(e) = settings::save(&saved) {
                        log::warn!("saving speed: {e:#}");
                    }
                    // Reaching for the card isn't taking over.
                    crate::mac::watch::forget_person();
                    cx.notify();
                }))
                .child(name)
        });
        let what = SPEEDS.iter().find(|s| s.0 == current).map_or("", |s| s.2);
        div()
            .h(px(SPEED))
            .flex_none()
            .flex()
            .flex_col()
            .child(label("Speed"))
            .child(
                div()
                    .h(px(30.))
                    .p(px(2.))
                    .flex()
                    .rounded_full()
                    .bg(rgba(0xffffff0d))
                    .children(steps),
            )
            .child(
                div()
                    .h(px(20.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(hsla(0., 0., 1., 0.5))
                    .child(what),
            )
    }

    /// The provider and model in use; a click opens the settings window.
    fn model(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = crate::agent::providers::load();
        let name = crate::agent::providers::provider(&choice.provider).name;
        let model = choice.model.rsplit('/').next().unwrap_or("").to_string();
        let value = if model.is_empty() {
            "Choose a model".to_string()
        } else {
            format!("{name} · {model}")
        };
        div()
            .id("model")
            .h(px(MODEL - 6.))
            .mb(px(6.))
            .flex_none()
            .px(px(10.))
            .gap_2()
            .flex()
            .items_center()
            .rounded(px(10.))
            .bg(rgba(0xffffff0d))
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0xffffff17)))
            .on_click(cx.listener(|this, _, _, _| {
                let _ = this
                    .msgs
                    .try_send(Msg::Settings(super::settings::Page::Model));
            }))
            .child(div().text_color(hsla(0., 0., 1., 0.55)).child("Model"))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_right()
                    .text_color(hsla(0., 0., 1., 0.9))
                    .child(SharedString::from(value)),
            )
            .child(div().text_color(hsla(0., 0., 1., 0.4)).child("›"))
    }

    /// The version, which checks for an update when clicked, or a button
    /// that installs the one on offer.
    fn version(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(v) = &self.update {
            return div()
                .id("update")
                .mr(px(6.))
                .px(px(10.))
                .py(px(3.))
                .rounded_full()
                .bg(accent().opacity(0.22))
                .text_color(accent())
                .text_xs()
                .cursor_pointer()
                .hover(|d| d.bg(accent().opacity(0.32)))
                .on_click(cx.listener(|this, _, _, _| {
                    let _ = this.msgs.try_send(Msg::Update);
                }))
                .child(SharedString::from(format!("Update to {v}")))
                .into_any_element();
        }
        let enabled = crate::update::enabled();
        div()
            .id("version")
            .mr(px(6.))
            .px(px(8.))
            .py(px(3.))
            .rounded_full()
            .text_xs()
            .text_color(hsla(0., 0., 1., 0.4))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgba(0xffffff12)).text_color(hsla(0., 0., 1., 0.8)))
                    .on_click(cx.listener(|this, _, _, _| {
                        let _ = this.msgs.try_send(Msg::CheckUpdates);
                    }))
            })
            .child(SharedString::from(format!("v{}", crate::update::VERSION)))
            .into_any_element()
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

/// A small section heading.
fn label(text: &'static str) -> impl IntoElement {
    div()
        .h(px(22.))
        .flex_none()
        .px(px(10.))
        .flex()
        .items_center()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(hsla(0., 0., 1., 0.45))
        .child(text)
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
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(hsla(0., 0., 1., 0.45))
                .child("None yet. Add one, or say \u{201c}always use Chrome\u{201d}.")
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
                    .text_color(hsla(0., 0., 1., 0.95))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .child(self.version(cx))
            .child(
                div()
                    .id("close")
                    .size(px(24.))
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
        let field = div().h(px(FIELD)).flex_none().pt(px(6.)).pb(px(6.)).child(
            div()
                .size_full()
                .px(px(12.))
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
                        .text_size(px(13.))
                        .child(self.input.clone()),
                ),
        );
        div().size_full().p(px(8.)).child(
            div()
                .size_full()
                .px(px(10.))
                .flex()
                .flex_col()
                .rounded(px(18.))
                .bg(rgba(0x262628f7))
                .border_1()
                .border_color(hsla(0., 0., 1., 0.16))
                .shadow_lg()
                .text_size(px(13.))
                .child(header)
                .child(self.model(cx))
                .child(self.speed(cx))
                .child(label("Custom instructions"))
                .child(div().flex_1().child(list))
                .child(field),
        )
    }
}
