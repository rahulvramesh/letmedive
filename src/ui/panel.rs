//! The command bar: one frosted pill at the bottom of the screen with a mic
//! on the right. It never changes size. Idle it is the input; while the
//! agent works it shows the current step and a stop button; while you talk
//! it shows your words and the mic becomes a live waveform. Results and
//! messages appear as bubbles (see `bubble.rs`), not here.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Context, Entity, Focusable as _, Hsla, SharedString,
    Subscription, Window, div, hsla, prelude::*, px, rgba,
};
use tokio::sync::mpsc::UnboundedSender;

use super::native;
use super::text_input::{Submitted, TextInput};
use super::{Heard, Msg};
use crate::agent::llm::truncate;
use crate::agent::settings::{self, Speed};
use crate::agent::{AgentEvent, Command};
use crate::mac::ear::EarEvent;

/// The window, including an 8 pt margin around the pill for its shadow.
pub const SIZE: (f64, f64) = (600.0, 68.0);

const SPEEDS: [(Speed, &str, &str); 3] = [
    (
        Speed::Deliberate,
        "›",
        "Deliberate: slow moves, 6 s to cancel a send",
    ),
    (
        Speed::Balanced,
        "››",
        "Balanced: normal pace, 4 s to cancel a send",
    ),
    (
        Speed::Fast,
        "›››",
        "Fast: quickest moves, 3 s to cancel a send",
    ),
];

const PLACEHOLDER: &str = "Control computer";
const PLACEHOLDER_LISTENING: &str = "Talk or type";
const PLACEHOLDER_STEER: &str = "Change direction or add to it…";

fn accent(alpha: f32) -> Hsla {
    hsla(0.70, 0.95, 0.78, alpha)
}

pub struct Panel {
    pub input: Entity<TextInput>,
    running: bool,
    /// The input is open while the agent works, to steer it.
    steering: bool,
    current: SharedString,
    say: String,
    /// The microphone is open.
    listening: bool,
    /// Microphone loudness, smoothed, 0 to 1.
    level: f32,
    /// Words of the phrase being spoken, or a note about the microphone.
    heard: SharedString,
    /// Speech in progress: Apple's phrases are numbered here, the cloud's by
    /// the ear. `finished` is the last phrase sent whole and `newest` the
    /// latest snapshot of one still being spoken; older replies are stale.
    apple_phrase: u64,
    finished: Option<u64>,
    newest: Option<(u64, u32)>,
    /// What was last sent as said so far, so repeats aren't sent again.
    so_far: String,
    /// Bumped by each of Apple's partial results, so only a pause sends one.
    partial_gen: u64,
    /// What the control under the pointer does, shown in the bar.
    hover_note: Option<SharedString>,
    cmd: UnboundedSender<Command>,
    msgs: async_channel::Sender<Msg>,
    hint: Arc<Mutex<Option<i32>>>,
    _submit: Subscription,
}

impl Panel {
    pub fn new(
        cmd: UnboundedSender<Command>,
        msgs: async_channel::Sender<Msg>,
        hint: Arc<Mutex<Option<i32>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Read the saved speed now, so the switch shows it before any task.
        settings::load();
        let input = cx.new(|cx| TextInput::new(PLACEHOLDER, cx));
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
            current: SharedString::default(),
            say: String::new(),
            listening: false,
            level: 0.0,
            heard: SharedString::default(),
            apple_phrase: 0,
            finished: None,
            newest: None,
            so_far: String::new(),
            partial_gen: 0,
            hover_note: None,
            cmd,
            msgs,
            hint,
            _submit: submit,
        }
    }

    /// ⌥Space: focus the input; while running, it steers the agent.
    pub fn open_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.steering = true;
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Microphone events. Speech reaches the agent before you finish: at
    /// each pause, what you have said so far starts a task or updates the
    /// one it started, and the finished phrase replaces it.
    pub fn ear(&mut self, event: &EarEvent, cx: &mut Context<Self>) {
        match event {
            EarEvent::Engine { .. } => {
                // A new recognizer numbers its phrases from zero again.
                self.finished = None;
                self.newest = None;
                self.listening = true;
                self.heard = SharedString::default();
                self.refresh_placeholder(cx);
            }
            EarEvent::Stopped => {
                self.listening = false;
                self.level = 0.0;
                self.heard = SharedString::default();
                self.refresh_placeholder(cx);
            }
            EarEvent::Level { v } => {
                // Rise fast, fall slowly, so bars don't flicker between words.
                self.level = if *v > self.level {
                    *v
                } else {
                    self.level * 0.7 + v * 0.3
                };
            }
            EarEvent::Speech => self.heard = "…".into(),
            EarEvent::Partial { text } => {
                self.heard = text.clone().into();
                // Words stop changing when you pause: send them then.
                self.partial_gen += 1;
                let (generation, text, phrase) =
                    (self.partial_gen, text.clone(), self.apple_phrase);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                    let _ = this.update(cx, |p, cx| {
                        if p.partial_gen == generation && text.split_whitespace().count() >= 2 {
                            p.speak(text, phrase, false, cx);
                        }
                    });
                })
                .detach();
            }
            // The cloud's snapshots so far keep their words on show.
            EarEvent::Utterance { partial: true, .. } => {}
            EarEvent::Utterance { .. } => self.heard = "Transcribing…".into(),
            EarEvent::Final { text } => {
                self.heard = SharedString::default();
                self.partial_gen += 1;
                self.speak(text.clone(), self.apple_phrase, true, cx);
                self.apple_phrase += 1;
            }
            // Notes, such as falling back to cloud speech, only go to the log.
            EarEvent::Note { .. } => {}
            EarEvent::Error { msg } => self.heard = truncate(msg, 80).into(),
        }
        cx.notify();
    }

    /// The cloud transcriber's text for a phrase, or for the part said so
    /// far, or nothing if it heard none. Replies can arrive out of order.
    pub fn heard(&mut self, text: Option<String>, which: Heard, cx: &mut Context<Self>) {
        let text = text.filter(|t| !t.trim().is_empty());
        if which.partial {
            let stale = self.finished.is_some_and(|f| which.phrase <= f)
                || self
                    .newest
                    .is_some_and(|(p, k)| p == which.phrase && which.k <= k);
            if let Some(text) = text.filter(|_| !stale) {
                self.newest = Some((which.phrase, which.k));
                self.heard = format!("{text}…").into();
                self.speak(text, which.phrase, false, cx);
            }
            return;
        }
        self.heard = SharedString::default();
        self.finished = Some(which.phrase);
        match text {
            Some(text) => self.speak(text, which.phrase, true, cx),
            None => cx.notify(),
        }
    }

    /// The person is partway through a phrase the agent already started on.
    pub fn mid_phrase(&self) -> bool {
        !self.so_far.is_empty()
    }

    /// Sends speech to the agent: what was said so far, or the whole phrase.
    fn speak(&mut self, text: String, phrase: u64, finished: bool, cx: &mut Context<Self>) {
        let words = |t: &str| -> String {
            t.chars()
                .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                .collect::<String>()
                .to_lowercase()
        };
        if !finished && words(&text) == words(&self.so_far) {
            return;
        }
        if finished {
            self.so_far.clear();
            if self.running {
                self.current = format!("Got it: {}", truncate(&text, 60)).into();
                self.steering = false;
            }
        } else {
            self.so_far = text.clone();
        }
        let _ = self.msgs.try_send(Msg::Dismiss);
        let hint_pid = *self.hint.lock().unwrap();
        let _ = self.cmd.send(Command::Speech {
            text,
            phrase,
            finished,
            hint_pid,
        });
        cx.notify();
    }

    fn submit(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.current = format!("Got it: {}", truncate(&text, 60)).into();
            self.steering = false;
            native::resign_key(window);
        }
        let _ = self.msgs.try_send(Msg::Dismiss);
        let hint_pid = *self.hint.lock().unwrap();
        let _ = self.cmd.send(Command::Submit { text, hint_pid });
        cx.notify();
    }

    fn refresh_placeholder(&self, cx: &mut Context<Self>) {
        let text = match (self.running, self.listening) {
            (true, _) => PLACEHOLDER_STEER,
            (false, true) => PLACEHOLDER_LISTENING,
            (false, false) => PLACEHOLDER,
        };
        self.input.update(cx, |i, cx| i.set_placeholder(text, cx));
    }

    pub fn apply(&mut self, event: &AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AgentEvent::Started { task } => {
                self.running = true;
                self.steering = false;
                self.say.clear();
                self.current = truncate(task, 70).into();
                self.refresh_placeholder(cx);
                native::resign_key(window);
            }
            AgentEvent::Status(s) => match s.as_str() {
                "Looking" => self.current = "Looking at the screen…".into(),
                "Thinking" => {
                    self.say.clear();
                    self.current = "Thinking…".into();
                }
                _ => {}
            },
            AgentEvent::Say(t) => {
                self.say.push_str(t);
                self.current = truncate(self.say.trim(), 90).into();
            }
            AgentEvent::Action { label } => self.current = truncate(label, 90).into(),
            AgentEvent::Paused(true) => self.current = "Paused while you use the Mac".into(),
            AgentEvent::Paused(false) => self.current = "Back to it…".into(),
            AgentEvent::ActionResult { ok: false, text } => {
                self.current = format!("⚠ {}", truncate(text, 80)).into()
            }
            AgentEvent::Finished { .. } => {
                self.running = false;
                self.steering = false;
                self.refresh_placeholder(cx);
            }
            _ => return,
        }
        cx.notify();
    }

    /// Five bars that dance with your voice while the microphone is open.
    fn waveform(&self) -> gpui::AnyElement {
        let level = self.level;
        let bars = (0..5).map(move |k| {
            div()
                .w(px(3.))
                .rounded_full()
                .bg(accent(1.0))
                .with_animation(
                    ("bar", k),
                    Animation::new(Duration::from_millis(700 + 130 * k as u64)).repeat(),
                    move |d, t| {
                        let wobble = 0.5 + 0.5 * (t * std::f32::consts::TAU).sin();
                        let shape = [0.55, 0.85, 1.0, 0.8, 0.6][k];
                        d.h(px(3. + 15. * shape * level * (0.6 + 0.4 * wobble)))
                    },
                )
        });
        div()
            .w(px(25.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_between()
            .children(bars)
            .into_any_element()
    }

    /// The mic button: a microphone when muted, the waveform when listening.
    fn mic(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let color = hsla(0., 0., 1., 0.72);
        let glyph = div()
            .w(px(14.))
            .h(px(20.))
            .relative()
            .child(
                div()
                    .absolute()
                    .left(px(3.5))
                    .top_0()
                    .w(px(7.))
                    .h(px(12.))
                    .rounded_full()
                    .border_1()
                    .border_color(color),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.))
                    .w(px(14.))
                    .h(px(9.))
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .rounded_b(px(7.))
                    .border_color(color),
            )
            .child(
                div()
                    .absolute()
                    .left(px(6.5))
                    .top(px(15.))
                    .w(px(1.))
                    .h(px(4.))
                    .bg(color),
            );
        div()
            .id("mic")
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0xffffff14)))
            .on_click(cx.listener(|this, _, _, _| {
                let _ = this.msgs.try_send(Msg::Mic);
            }))
            .map(|d| {
                if self.listening {
                    d.child(self.waveform())
                } else {
                    d.child(glyph)
                }
            })
    }

    /// Shows what a hovered control does in place of the bar's text, and
    /// clears it when the pointer leaves that control.
    fn note(&mut self, hovered: bool, text: &'static str, cx: &mut Context<Self>) {
        if hovered {
            self.hover_note = Some(text.into());
        } else if self.hover_note.as_deref() == Some(text) {
            self.hover_note = None;
        }
        cx.notify();
    }

    /// Opens the custom instructions card: a list glyph of three lines.
    fn instructions_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let color = hsla(0., 0., 1., 0.72);
        let lines = [16., 16., 10.].map(|w| div().w(px(w)).h(px(2.)).rounded_full().bg(color));
        div()
            .id("instructions")
            .size(px(36.))
            .flex_none()
            .flex()
            .flex_col()
            // Lines flush left, so the short last one reads as a list.
            .items_start()
            .pl(px(10.))
            .justify_center()
            .gap(px(3.5))
            .rounded_full()
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0xffffff14)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.note(
                    *hovered,
                    "Custom instructions: what Letmedive always does",
                    cx,
                )
            }))
            .on_click(cx.listener(|this, _, _, _| {
                let _ = this.msgs.try_send(Msg::Instructions);
            }))
            .children(lines)
    }

    /// Three steps, one to three chevrons, for how fast the agent moves.
    /// Clicking saves the setting; the agent reads it on every move, so it
    /// applies mid-task too. A voice request changes the same setting.
    fn speed_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = settings::speed();
        let steps = SPEEDS.iter().enumerate().map(|(k, &(speed, glyph, _))| {
            let on = speed == current;
            div()
                .id(("speed", k))
                .h_full()
                .px(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(15.))
                .font_weight(gpui::FontWeight::BOLD)
                .map(|d| {
                    if on {
                        d.bg(accent(0.24)).text_color(accent(1.0))
                    } else {
                        d.text_color(hsla(0., 0., 1., 0.42))
                            .hover(|d| d.bg(rgba(0xffffff14)).text_color(hsla(0., 0., 1., 0.8)))
                    }
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.note(*hovered, SPEEDS[k].2, cx)
                }))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let mut saved = settings::load();
                    saved.action_speed = speed;
                    if let Err(e) = settings::save(&saved) {
                        log::warn!("saving speed: {e:#}");
                    }
                    // Reaching for the switch isn't taking over.
                    crate::mac::watch::forget_person();
                    cx.notify();
                }))
                .child(glyph)
        });
        div()
            .id("speed-switch")
            .flex_none()
            .h(px(28.))
            .p(px(2.))
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgba(0xffffff0d))
            .children(steps)
    }

    /// The white stop button shown while the agent works.
    fn stop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("stop")
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(hsla(0., 0., 1., 0.95))
            .cursor_pointer()
            .hover(|d| d.bg(hsla(0., 0., 1., 1.)))
            .on_click(cx.listener(|this, _, _, _| {
                let _ = this.msgs.try_send(Msg::Stop);
            }))
            .child(
                div()
                    .size(px(12.))
                    .rounded(px(3.))
                    .bg(hsla(0., 0., 0.08, 1.)),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = |text: SharedString, color: Hsla| {
            div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(color)
                .child(text)
        };
        let content = if let Some(note) = self.hover_note.clone() {
            line(note, accent(1.0)).into_any_element()
        } else if !self.heard.is_empty() {
            line(self.heard.clone(), accent(1.0)).into_any_element()
        } else if self.running && !self.steering {
            line(self.current.clone(), hsla(0., 0., 1., 0.9)).into_any_element()
        } else {
            div()
                .flex_1()
                .overflow_hidden()
                .text_size(px(20.))
                .child(self.input.clone())
                .into_any_element()
        };
        let pill = div()
            .size_full()
            .pl(px(22.))
            .pr(px(10.))
            .gap_1()
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgba(0x262628f7))
            .border_1()
            .border_color(if self.running {
                accent(0.45)
            } else {
                hsla(0., 0., 1., 0.16)
            })
            .shadow_lg()
            .text_size(px(17.))
            .child(content)
            .child(self.instructions_button(cx))
            .child(self.speed_switch(cx))
            .child(self.mic(cx))
            .when(self.running, |d| d.child(self.stop(cx)));
        div().size_full().p(px(8.)).child(pill)
    }
}
