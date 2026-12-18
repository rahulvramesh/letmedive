//! The command bar at the bottom of the screen. Idle, it is one input line
//! (plus the last result). While the agent works it shrinks to a slim pill
//! with the current step, so it never covers what the agent is doing.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Context, Entity, Focusable as _, Hsla, SharedString,
    Subscription, Window, div, ease_in_out, hsla, prelude::*, px, rgb, rgba,
};
use tokio::sync::mpsc::UnboundedSender;

use super::native;
use super::text_input::{Submitted, TextInput};
use crate::agent::llm::truncate;
use crate::agent::{AgentEvent, Command};

pub const IDLE_SIZE: (f64, f64) = (640.0, 72.0);
const RESULT_HEIGHT: f64 = 34.0;
const PILL_SIZE: (f64, f64) = (560.0, 64.0);

const IDLE_PLACEHOLDER: &str = "What should I do on your Mac?";

pub struct Panel {
    pub input: Entity<TextInput>,
    running: bool,
    /// The input line is open while the agent works, to steer it.
    steering: bool,
    phase: SharedString,
    current: SharedString,
    say: String,
    result: Option<(bool, SharedString)>,
    step_info: SharedString,
    runs: usize,
    size: (f64, f64),
    cmd: UnboundedSender<Command>,
    hint: Arc<Mutex<Option<i32>>>,
    _submit: Subscription,
}

impl Panel {
    pub fn new(
        cmd: UnboundedSender<Command>,
        hint: Arc<Mutex<Option<i32>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(IDLE_PLACEHOLDER, cx));
        let submit = cx.subscribe_in(
            &input,
            window,
            |this: &mut Panel, _, event: &Submitted, window, cx| {
                this.submit(event.0.clone(), window, cx)
            },
        );
        Panel {
            input,
            running: false,
            steering: false,
            phase: "Ready".into(),
            current: SharedString::default(),
            say: String::new(),
            result: None,
            step_info: SharedString::default(),
            runs: 0,
            size: IDLE_SIZE,
            cmd,
            hint,
            _submit: submit,
        }
    }

    fn wanted_size(&self) -> (f64, f64) {
        match (self.running, self.steering) {
            (true, false) => PILL_SIZE,
            (true, true) => (IDLE_SIZE.0, PILL_SIZE.1 + IDLE_SIZE.1 - 12.0),
            (false, _) => (
                IDLE_SIZE.0,
                IDLE_SIZE.1
                    + if self.result.is_some() {
                        RESULT_HEIGHT
                    } else {
                        0.0
                    },
            ),
        }
    }

    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.wanted_size();
        if size == self.size {
            return;
        }
        self.size = size;
        if let Some(ns) = native::ns_window(window) {
            // After this update ends, so GPUI hears about the new size.
            cx.spawn(async move |_, _| native::resize_bottom_center(&ns, size.0, size.1))
                .detach();
        }
    }

    /// ⌥Space: focus the input; while running, open the steering line.
    pub fn open_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.steering = true;
            self.fit(window, cx);
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn submit(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.current = format!("Got it: {}", truncate(&text, 60)).into();
            self.steering = false;
            self.fit(window, cx);
            native::resign_key(window);
        }
        let hint_pid = *self.hint.lock().unwrap();
        let _ = self.cmd.send(Command::Submit { text, hint_pid });
        cx.notify();
    }

    pub fn apply(&mut self, event: &AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AgentEvent::Started { task } => {
                self.running = true;
                self.steering = false;
                self.runs += 1;
                self.result = None;
                self.say.clear();
                self.step_info = SharedString::default();
                self.current = truncate(task, 70).into();
                self.input.update(cx, |i, cx| {
                    i.set_placeholder("Change direction or add to it…", cx)
                });
                self.fit(window, cx);
                native::set_click_through(window, true);
                native::resign_key(window);
            }
            AgentEvent::Status(s) => {
                if s == "Thinking" {
                    self.say.clear();
                }
                self.phase = s.clone().into();
                match s.as_str() {
                    "Looking" => self.current = "Looking at the screen…".into(),
                    "Thinking" => self.current = "Thinking…".into(),
                    _ => {}
                }
            }
            AgentEvent::Say(t) => {
                self.say.push_str(t);
                self.current = truncate(self.say.trim(), 90).into();
            }
            AgentEvent::Action { label } => {
                self.phase = "Acting".into();
                self.current = truncate(label, 90).into();
            }
            AgentEvent::ActionResult { ok: false, text } => {
                self.current = format!("⚠ {}", truncate(text, 80)).into()
            }
            AgentEvent::Timing {
                step,
                observe_ms,
                ttft_ms,
                model_ms,
                act_ms,
            } => {
                let total = (observe_ms + model_ms + act_ms) as f64 / 1000.0;
                let first = ttft_ms.unwrap_or(*model_ms) as f64 / 1000.0;
                self.step_info = format!("step {step} · {total:.1}s · model {first:.1}s").into();
            }
            AgentEvent::Finished { ok, summary } => {
                self.running = false;
                self.steering = false;
                self.phase = "Ready".into();
                self.result = Some((*ok, summary.clone().into()));
                self.input
                    .update(cx, |i, cx| i.set_placeholder(IDLE_PLACEHOLDER, cx));
                self.fit(window, cx);
                native::set_click_through(window, false);
            }
            _ => return,
        }
        cx.notify();
    }

    fn dot(&self) -> gpui::AnyElement {
        let dot = div()
            .size(px(9.))
            .flex_none()
            .rounded_full()
            .bg(if self.running {
                rgb(0x9d8cff)
            } else {
                rgb(0x3ecf8e)
            });
        if self.running {
            dot.with_animation(
                ("pulse", self.runs),
                Animation::new(Duration::from_millis(1000))
                    .repeat()
                    .with_easing(ease_in_out),
                |d, t| d.opacity(0.35 + 0.65 * (1.0 - (2.0 * t - 1.0).abs())),
            )
            .into_any_element()
        } else {
            dot.into_any_element()
        }
    }

    fn input_row(&self) -> impl IntoElement {
        div()
            .h(px(56.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .child(self.dot())
            .child(div().flex_1().overflow_hidden().child(self.input.clone()))
            .child(
                div()
                    .text_xs()
                    .text_color(rgba(0xffffff4d))
                    .child(if self.running {
                        "↵ steer"
                    } else {
                        "↵ · ⌥Space"
                    }),
            )
    }

    fn pill_row(&self) -> impl IntoElement {
        div()
            .h(px(48.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .child(self.dot())
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_sm()
                    .text_color(rgb(0xece9ff))
                    .child(self.current.clone()),
            )
            .when(!self.step_info.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgba(0xffffff59))
                        .child(self.step_info.clone()),
                )
            })
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py(px(2.))
                    .rounded_full()
                    .bg(rgba(0xffffff14))
                    .text_xs()
                    .text_color(rgba(0xffffffa6))
                    .child("Esc Esc stops"),
            )
    }
}

fn result_colors(ok: bool) -> (&'static str, Hsla) {
    if ok {
        ("✓", hsla(0.42, 0.7, 0.6, 1.))
    } else {
        ("!", hsla(0.02, 0.85, 0.68, 1.))
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let card = div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(rgba(0x141419f0))
            .border_1()
            .border_color(if self.running {
                rgba(0x8b7bff59)
            } else {
                rgba(0xffffff1c)
            })
            .overflow_hidden();
        let card = if self.running {
            card.child(self.pill_row())
                .when(self.steering, |d| d.child(self.input_row()))
        } else {
            card.child(self.input_row())
                .when_some(self.result.clone(), |d, (ok, text)| {
                    let (icon, color) = result_colors(ok);
                    d.child(
                        div()
                            .px_4()
                            .pb_2()
                            .flex()
                            .gap_2()
                            .items_center()
                            .text_sm()
                            .child(div().flex_none().text_color(color).child(icon))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(rgba(0xffffffd9))
                                    .child(text),
                            ),
                    )
                })
        };
        div().size_full().p(px(8.)).child(card)
    }
}
