//! The settings window: which provider and model Letmedive uses and how much
//! it thinks, and the macOS permissions it needs, each with its live status
//! and a button that asks for it. It opens by itself at launch while a
//! required permission is missing. Speed and custom instructions stay in
//! the small card above the bar.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, Focusable as _, Hsla, SharedString, Subscription, Task,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, div, hsla, point, prelude::*, px, rgba, size,
};

use super::Msg;
use super::text_input::{Submitted, TextInput};
use crate::agent::providers::{self, Choice, PROVIDERS, Style, Thinking};
use crate::mac::permissions::{self, Permission, Status};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Model,
    Permissions,
}

const WIDTH: f32 = 620.0;
const HEIGHT: f32 = 600.0;
/// Models listed before the person has to narrow the list down.
const MAX_LISTED: usize = 200;

enum Load {
    Idle,
    Loading,
    Done,
    Failed(String),
}

pub struct Settings {
    page: Page,
    choice: Choice,
    editing_key: bool,
    key_input: Entity<TextInput>,
    url_input: Entity<TextInput>,
    filter_input: Entity<TextInput>,
    models: Vec<String>,
    load: Load,
    /// Bumped per model list request, so an old answer can't land late.
    generation: u64,
    status: [Status; 4],
    /// Asked macOS this session, so the button now opens System Settings.
    asked: [bool; 4],
    rt: tokio::runtime::Handle,
    msgs: async_channel::Sender<Msg>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(
    cx: &mut App,
    page: Page,
    rt: tokio::runtime::Handle,
    msgs: async_channel::Sender<Msg>,
) -> Task<anyhow::Result<WindowHandle<Settings>>> {
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Letmedive Settings".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.), px(18.))),
            }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| Settings::new(page, rt, msgs, window, cx)),
    )
}

fn statuses() -> [Status; 4] {
    permissions::ALL.map(Permission::status)
}

fn accent() -> Hsla {
    hsla(0.70, 0.95, 0.78, 1.)
}

fn green() -> Hsla {
    hsla(0.38, 0.62, 0.55, 1.)
}

fn text(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha)
}

/// sk-or-v1-…a1b2
fn masked(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 10 {
        return "•".repeat(chars.len());
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

impl Settings {
    fn new(
        page: Page,
        rt: tokio::runtime::Handle,
        msgs: async_channel::Sender<Msg>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choice = providers::load();
        let key_input = cx.new(|cx| TextInput::new("Paste your API key, then press Return", cx));
        let url_input = cx.new(|cx| {
            let mut input = TextInput::new("https://example.com/v1, then press Return", cx);
            input.set_text(choice.base_url.clone(), cx);
            input
        });
        let filter_input = cx.new(|cx| TextInput::new("Search models, or type a model id", cx));
        let subscriptions = vec![
            cx.subscribe_in(&key_input, window, |this, _, e: &Submitted, _, cx| {
                this.choice.api_key = e.0.clone();
                this.editing_key = false;
                this.save(cx);
                this.fetch_models(cx);
            }),
            cx.subscribe_in(&url_input, window, |this, input, e: &Submitted, _, cx| {
                this.choice.base_url = e.0.clone();
                this.choice.custom_url = e.0.clone();
                input.update(cx, |i, cx| i.set_text(e.0.clone(), cx));
                this.save(cx);
                this.fetch_models(cx);
            }),
            // Return picks the model typed in, even one the list lacks.
            cx.subscribe_in(&filter_input, window, |this, _, e: &Submitted, _, cx| {
                let typed = e.0.clone();
                let exact = this.models.iter().find(|m| m.eq_ignore_ascii_case(&typed));
                let first = this.matching(&typed).into_iter().next();
                this.choose_model(exact.cloned().or(first).unwrap_or(typed), cx);
            }),
            // The list narrows as the person types.
            cx.observe(&filter_input, |_, _, cx| cx.notify()),
        ];
        let editing_key = choice.api_key.is_empty() && needs_key(&choice);
        let mut this = Settings {
            page,
            choice,
            editing_key,
            key_input,
            url_input,
            filter_input,
            models: Vec::new(),
            load: Load::Idle,
            generation: 0,
            status: statuses(),
            asked: [false; 4],
            rt,
            msgs,
            _subscriptions: subscriptions,
        };
        this.fetch_models(cx);
        // Check the permissions every second: the person turns them on in
        // System Settings, and the page should notice at once.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let now = statuses();
                let alive = this.update(cx, |s, cx| {
                    let mic = permissions::ALL
                        .iter()
                        .position(|p| *p == Permission::Microphone)
                        .unwrap_or(2);
                    if now[mic] == Status::Granted && s.status[mic] != Status::Granted {
                        let _ = s.msgs.try_send(Msg::MicAllowed);
                    }
                    if now != s.status {
                        s.status = now;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Shows a page and brings the window forward.
    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        window.activate_window();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = providers::save(&self.choice) {
            log::warn!("saving the model settings: {e:#}");
        }
        cx.notify();
    }

    fn fetch_models(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.models.clear();
        let (base, key) = (self.choice.base_url.clone(), self.choice.api_key.clone());
        if base.trim().is_empty() || (key.trim().is_empty() && needs_key(&self.choice)) {
            self.load = Load::Idle;
            cx.notify();
            return;
        }
        self.load = Load::Loading;
        let generation = self.generation;
        let (tx, rx) = async_channel::bounded(1);
        // reqwest runs on the app's tokio runtime, not GPUI's executor.
        self.rt.spawn(async move {
            let _ = tx.send(providers::list_models(&base, &key).await).await;
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.recv().await else { return };
            let _ = this.update(cx, |s, cx| {
                if s.generation != generation {
                    return;
                }
                match result {
                    Ok(models) => {
                        s.models = models;
                        s.load = Load::Done;
                    }
                    Err(e) => s.load = Load::Failed(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_provider(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if id == self.choice.provider {
            return;
        }
        let c = &mut self.choice;
        if !c.api_key.is_empty() {
            c.api_keys.insert(c.provider.clone(), c.api_key.clone());
        }
        if !c.model.is_empty() {
            c.models.insert(c.provider.clone(), c.model.clone());
        }
        if c.provider == "custom" {
            c.custom_url = c.base_url.clone();
        }
        let p = providers::provider(id);
        c.provider = id.to_string();
        c.api_key = c.api_keys.get(id).cloned().unwrap_or_default();
        c.base_url = if p.base_url.is_empty() {
            c.custom_url.clone()
        } else {
            p.base_url.to_string()
        };
        c.model = c
            .models
            .get(id)
            .cloned()
            .unwrap_or_else(|| p.model.to_string());
        self.url_input
            .update(cx, |i, cx| i.set_text(self.choice.base_url.clone(), cx));
        self.filter_input.update(cx, |i, cx| i.set_text("", cx));
        self.editing_key = self.choice.api_key.is_empty() && needs_key(&self.choice);
        if self.editing_key {
            window.focus(&self.key_input.focus_handle(cx), cx);
        }
        self.save(cx);
        self.fetch_models(cx);
    }

    fn choose_model(&mut self, model: String, cx: &mut Context<Self>) {
        if model.trim().is_empty() {
            return;
        }
        self.choice.model = model;
        // DeepSeek models only have on and off.
        if providers::style(&self.choice.provider, &self.choice.model) == Style::DeepSeek
            && self.choice.thinking != Thinking::Off
        {
            self.choice.thinking = Thinking::High;
        }
        self.filter_input.update(cx, |i, cx| i.set_text("", cx));
        self.save(cx);
    }

    fn matching(&self, filter: &str) -> Vec<String> {
        let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
        self.models
            .iter()
            .filter(|m| {
                let m = m.to_lowercase();
                words.iter().all(|w| m.contains(w))
            })
            .cloned()
            .collect()
    }

    fn tab(
        &self,
        page: Page,
        label: &'static str,
        dot: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let on = self.page == page;
        div()
            .id(label)
            .h(px(30.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .map(|d| {
                if on {
                    d.bg(rgba(0xffffff1a)).text_color(text(0.95))
                } else {
                    d.text_color(text(0.55))
                        .hover(|d| d.bg(rgba(0xffffff0d)).text_color(text(0.85)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
            .child(label)
            .when(dot, |d| {
                d.child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(hsla(0.02, 0.85, 0.6, 1.)),
                )
            })
    }

    fn model_page(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let chips = PROVIDERS.iter().map(|p| {
            let on = p.id == self.choice.provider;
            div()
                .id(p.id)
                .h(px(30.))
                .px(px(13.))
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_size(px(13.))
                .map(|d| {
                    if on {
                        d.bg(accent().opacity(0.2))
                            .border_color(accent().opacity(0.7))
                            .text_color(accent())
                    } else {
                        d.border_color(text(0.14))
                            .text_color(text(0.8))
                            .hover(|d| d.bg(rgba(0xffffff0f)).border_color(text(0.3)))
                    }
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.choose_provider(p.id, window, cx)),
                )
                .child(p.name)
        });
        let provider = providers::provider(&self.choice.provider);

        let url = (provider.id == "custom")
            .then(|| section("Address").child(field(self.url_input.clone(), None)));

        let key = needs_key(&self.choice).then(|| {
            let get = (!provider.key_url.is_empty()).then(|| {
                let url = provider.key_url;
                link("get-key", "Get a key ↗").on_click(move |_, _, cx| cx.open_url(url))
            });
            let body = if self.editing_key {
                field(self.key_input.clone(), None).into_any_element()
            } else {
                div()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(9.))
                            .bg(rgba(0xffffff0d))
                            .text_size(px(13.))
                            .font_family("Menlo")
                            .text_color(text(0.75))
                            .child(masked(&self.choice.api_key)),
                    )
                    .child(button("change-key", "Change", false).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.editing_key = true;
                            window.focus(&this.key_input.focus_handle(cx), cx);
                            cx.notify();
                        },
                    )))
                    .into_any_element()
            };
            section("API key")
                .when_some(get, |d, g| d.child(g))
                .child(body)
        });

        let filter = self.filter_input.read(cx).text();
        let matches = self.matching(&filter);
        let total = matches.len();
        let listed = total.min(MAX_LISTED);
        let current = self.choice.model.clone();
        let rows = matches
            .into_iter()
            .take(MAX_LISTED)
            .enumerate()
            .map(|(k, m)| {
                let on = m == current;
                let id = m.clone();
                div()
                    .id(("model", k))
                    .h(px(28.))
                    .flex_none()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .map(|d| {
                        if on {
                            d.bg(accent().opacity(0.18)).text_color(accent())
                        } else {
                            d.text_color(text(0.82)).hover(|d| d.bg(rgba(0xffffff0f)))
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_model(id.clone(), cx)))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(m),
                    )
                    .when(on, |d| d.child("✓"))
            });
        let note: SharedString = match &self.load {
            Load::Idle if needs_key(&self.choice) && self.choice.api_key.is_empty() => {
                "Add your API key to see the models.".into()
            }
            Load::Idle => "Enter the address to see the models.".into(),
            Load::Loading => "Loading models…".into(),
            Load::Failed(e) => format!(
                "Couldn't load the models ({e}). You can still type a model id and press Return."
            )
            .into(),
            Load::Done if listed == 0 && filter.is_empty() => {
                "The provider listed no models.".into()
            }
            Load::Done if listed == 0 => "No match. Press Return to use this id anyway.".into(),
            Load::Done if total > MAX_LISTED => {
                format!("Showing {MAX_LISTED} of {total}. Type to narrow it down.").into()
            }
            Load::Done if filter.is_empty() => format!("{} models", self.models.len()).into(),
            Load::Done => format!("{listed} of {} models", self.models.len()).into(),
        };
        let failed = matches!(self.load, Load::Failed(_));
        let model =
            section("Model")
                .child(div().text_size(px(12.)).text_color(text(0.6)).child(
                    if current.is_empty() {
                        "None chosen yet: pick one below.".to_string()
                    } else {
                        format!("Using {current}")
                    },
                ))
                .child(field(self.filter_input.clone(), Some("⌕")))
                .child(
                    div()
                        .id("models")
                        .h(px(116.))
                        .p(px(4.))
                        .rounded(px(10.))
                        .bg(rgba(0x0000002e))
                        .border_1()
                        .border_color(text(0.08))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if failed {
                            hsla(0.02, 0.8, 0.68, 1.)
                        } else {
                            text(0.45)
                        })
                        .child(note),
                );

        let style = providers::style(&self.choice.provider, &self.choice.model);
        let levels: &[(Thinking, &str)] = if style == Style::DeepSeek {
            &[(Thinking::Off, "Off"), (Thinking::High, "On")]
        } else {
            &[
                (Thinking::Off, "Off"),
                (Thinking::Low, "Low"),
                (Thinking::Medium, "Medium"),
                (Thinking::High, "High"),
            ]
        };
        let now = self.choice.thinking;
        let steps = levels.iter().enumerate().map(|(k, &(level, name))| {
            let on = level == now;
            div()
                .id(("think", k))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(13.))
                .map(|d| {
                    if on {
                        d.bg(accent().opacity(0.24)).text_color(accent())
                    } else {
                        d.text_color(text(0.6))
                            .hover(|d| d.bg(rgba(0xffffff12)).text_color(text(0.9)))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choice.thinking = level;
                    this.save(cx);
                }))
                .child(name)
        });
        let explain = match (style, now) {
            (Style::DeepSeek, Thinking::Off) => "Fastest: it acts right away. Best for most tasks.",
            (Style::DeepSeek, _) => "It reasons briefly before each step. A little slower.",
            (Style::Effort, Thinking::Off) => {
                "Sends no thinking setting, so the model uses its own default."
            }
            (Style::OpenRouter, Thinking::Off) => "Fastest: it acts right away.",
            (_, Thinking::Low) => "A short think before each step.",
            (_, Thinking::Medium) => "Thinks longer before each step. Slower.",
            (_, Thinking::High) => "Thinks hardest before each step. Slowest.",
        };
        let thinking = section("Thinking")
            .child(
                div()
                    .h(px(32.))
                    .p(px(3.))
                    .flex()
                    .rounded(px(9.))
                    .bg(rgba(0xffffff0d))
                    .children(steps),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(text(0.5))
                    .child(explain),
            );

        div()
            .id("model-page")
            .size_full()
            .overflow_y_scroll()
            .px(px(28.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(section("Provider").child(div().flex().flex_wrap().gap(px(8.)).children(chips)))
            .children(url)
            .children(key)
            .child(model)
            .child(thinking)
    }

    fn permissions_page(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = permissions::ready();
        let restart = permissions::ALL.iter().any(|p| p.needs_restart());
        let rows = permissions::ALL.iter().enumerate().map(|(k, &p)| {
            let status = self.status[k];
            let (glyph, tile) = match p {
                Permission::Accessibility => ("👆", hsla(0.58, 0.75, 0.5, 1.)),
                Permission::ScreenRecording => ("🖥️", hsla(0.0, 0.7, 0.55, 1.)),
                Permission::Microphone => ("🎙️", hsla(0.08, 0.85, 0.52, 1.)),
                Permission::InputMonitoring => ("⌨️", hsla(0.75, 0.55, 0.55, 1.)),
            };
            let action = if status == Status::Granted {
                div()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_full()
                    .bg(green().opacity(0.16))
                    .text_color(green())
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("✓  Allowed")
                    .into_any_element()
            } else if status == Status::NotAsked && !self.asked[k] {
                button(("allow", k), "Allow…", true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.asked[k] = true;
                        p.request();
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                button(("open", k), "Open Settings", true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.asked[k] = true;
                        p.open_settings();
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let waiting = status != Status::Granted && self.asked[k];
            div()
                .p(px(14.))
                .flex()
                .items_center()
                .gap(px(14.))
                .rounded(px(12.))
                .bg(rgba(0xffffff0a))
                .border_1()
                .border_color(if status == Status::Granted {
                    green().opacity(0.25)
                } else if p.required() {
                    text(0.14)
                } else {
                    text(0.08)
                })
                .child(
                    div()
                        .size(px(40.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(tile)
                        .text_size(px(20.))
                        .child(glyph),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(text(0.95))
                                        .child(p.title()),
                                )
                                .child(
                                    div()
                                        .px(px(6.))
                                        .rounded(px(4.))
                                        .text_size(px(10.))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .map(|d| {
                                            if p.required() {
                                                d.bg(accent().opacity(0.18)).text_color(accent())
                                            } else {
                                                d.bg(rgba(0xffffff12)).text_color(text(0.5))
                                            }
                                        })
                                        .child(if p.required() { "REQUIRED" } else { "OPTIONAL" }),
                                ),
                        )
                        .child(div().text_size(px(12.)).text_color(text(0.6)).child(p.why()))
                        .when(waiting, |d| {
                            let prompt = p == Permission::Microphone && status == Status::NotAsked;
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(accent())
                                    .child(if prompt {
                                        "Choose Allow in the macOS prompt."
                                    } else {
                                        "Turn on Letmedive in the list that opens. This page updates by itself."
                                    }),
                            )
                            // A switch left on for an earlier build looks on but
                            // doesn't apply: a reset makes a fresh entry. Some macOS
                            // versions also report a new grant only to a fresh launch.
                            .when(p.required(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .text_color(text(0.5))
                                        .child("Switch already on?")
                                        .child(link(("reset", k), "Reset and ask again").on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                p.reset();
                                                p.request();
                                                this.asked[k] = true;
                                                cx.notify();
                                            }),
                                        ))
                                        .child("·")
                                        .child(link(("restart", k), "Restart Letmedive").on_click(|_, _, cx| {
                                            permissions::relaunch();
                                            cx.quit();
                                        })),
                                )
                            })
                        }),
                )
                .child(action)
        });

        let banner = if restart {
            Some(
                div()
                    .p(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(12.))
                    .bg(accent().opacity(0.14))
                    .border_1()
                    .border_color(accent().opacity(0.4))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(text(0.9))
                            .child("macOS applies the new permission after Letmedive restarts."),
                    )
                    .child(
                        button("restart", "Restart Letmedive", true).on_click(|_, _, cx| {
                            permissions::relaunch();
                            cx.quit();
                        }),
                    ),
            )
        } else {
            None
        };

        let (title, subtitle) = if ready {
            (
                "You're all set",
                "Letmedive has what it needs. Optional permissions add more.",
            )
        } else {
            (
                "Two permissions to get started",
                "Letmedive needs these to see your screen and act in other apps. It asks for nothing else.",
            )
        };
        div()
            .id("permissions-page")
            .size_full()
            .overflow_y_scroll()
            .px(px(28.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(text(0.97))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(text(0.6))
                            .child(subtitle),
                    ),
            )
            .children(banner)
            .children(rows)
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(text(0.5))
                    .child("Letmedive missing from a list? Drag it in from Finder.")
                    .when(permissions::bundle_path().is_some(), |d| {
                        d.child(
                            link("reveal", "Show in Finder")
                                .on_click(|_, _, _| permissions::reveal_app()),
                        )
                    }),
            )
    }
}

fn needs_key(choice: &Choice) -> bool {
    let local = ["http://localhost", "http://127.0.0.1"];
    !(choice.provider == "ollama" || local.iter().any(|l| choice.base_url.starts_with(l)))
}

/// A heading with its content below.
fn section(title: &'static str) -> gpui::Div {
    div().flex().flex_col().gap(px(8.)).child(
        div()
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(text(0.5))
            .child(title),
    )
}

fn field(input: Entity<TextInput>, icon: Option<&'static str>) -> impl IntoElement {
    div()
        .h(px(34.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(9.))
        .bg(rgba(0xffffff12))
        .border_1()
        .border_color(text(0.14))
        .text_size(px(13.))
        .when_some(icon, |d, i| d.child(div().text_color(text(0.45)).child(i)))
        .child(div().flex_1().overflow_hidden().child(input))
}

fn button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(30.))
        .px(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .map(|d| {
            if primary {
                d.bg(text(0.95))
                    .text_color(hsla(0., 0., 0.08, 1.))
                    .hover(|d| d.bg(text(1.)))
            } else {
                d.bg(rgba(0xffffff1a))
                    .text_color(text(0.9))
                    .hover(|d| d.bg(rgba(0xffffff2a)))
            }
        })
        .child(label)
}

fn link(id: impl Into<gpui::ElementId>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(accent())
        .hover(|d| d.underline())
        .child(label)
}

impl Render for Settings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let missing = !permissions::ready();
        let body = match self.page {
            Page::Model => self.model_page(cx).into_any_element(),
            Page::Permissions => self.permissions_page(cx).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgba(0x1c1c1eff))
            .text_color(text(0.9))
            // The title bar: traffic lights on the left, the pages centered.
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .child(self.tab(Page::Model, "Model", false, cx))
                    .child(self.tab(Page::Permissions, "Permissions", missing, cx)),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
