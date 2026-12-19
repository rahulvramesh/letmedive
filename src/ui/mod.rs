//! The GPUI app: the command panel and the screen overlay, a global hotkey,
//! and the pump that feeds agent events into both.

mod bubble;
mod drawing;
mod instructions;
mod native;
mod overlay;
mod panel;
mod review;
mod settings;
pub mod text_input;

use std::sync::{Arc, Mutex};

use futures_util::StreamExt as _;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{
    App, Bounds, KeyBinding, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    actions, point, prelude::*, px, size,
};

use crate::agent::{self, AgentEvent, Command, stt};
use crate::mac::ax;
use crate::mac::ear::{self, EarEvent};
use crate::mac::permissions::{self, Permission, Status};
use overlay::Overlay;
use panel::Panel;

actions!(letmedive, [Quit]);

pub(crate) enum Msg {
    Agent(AgentEvent),
    Ear(EarEvent),
    /// The cloud transcriber's text for a phrase, or for the part of it
    /// said so far.
    Heard(Option<String>, Heard),
    Toggle,
    Mic,
    Stop,
    /// A new command: the last message bubble goes away.
    Dismiss,
    /// The bubble with this number timed out.
    Expire(u64),
    /// The review card's buttons.
    CancelReview,
    Approve,
    /// The person clicked a drawing's ×.
    Erase(usize),
    /// Time to check whether the pointer is over a drawing.
    Hover,
    /// Open or close the settings card (speed and custom instructions).
    Instructions,
    /// The card now lists this many instructions.
    InstructionsResized(usize),
    /// Open the settings window at this page, or bring it forward.
    Settings(settings::Page),
    /// The person just allowed the microphone.
    MicAllowed,
}

/// Which transcription a [`Msg::Heard`] is: phrase number, whether it is
/// only the part said so far, and its order among those.
#[derive(Clone, Copy)]
pub(crate) struct Heard {
    pub phrase: u64,
    pub partial: bool,
    pub k: u32,
}

/// A drawing's × window, the area that shows it, and whether it shows.
struct CloseButton {
    id: usize,
    area: (f64, f64, f64, f64),
    window: gpui::WindowHandle<drawing::Closer>,
    shown: bool,
}

pub fn run() {
    let rt = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime"),
    ));
    let me = std::process::id() as i32;
    // The app the person was in before Letmedive; the agent starts there.
    let hint = Arc::new(Mutex::new(
        ax::focused_app().map(|(pid, _)| pid).filter(|p| *p != me),
    ));
    let (ev_tx, ev_rx) = async_channel::unbounded::<AgentEvent>();
    let (key_tx, key_rx) = async_channel::unbounded::<Msg>();
    let (ear_tx, ear_rx) = async_channel::unbounded::<EarEvent>();
    let heard_tx = key_tx.clone();
    let panel_msgs = key_tx.clone();
    let takeover = std::env::var_os("LETMEDIVE_NO_TAKEOVER").is_none();
    // Permissions: rather than three macOS prompts at once, the settings
    // window opens at its Permissions page while anything required is
    // missing, or the microphone was never asked about. It asks for each
    // with a click and notices the moment one is turned on.
    permissions::remember_launch_state();
    crate::mac::input::pass_through::enable();
    let mic = Permission::Microphone.status();
    let onboard = !permissions::ready() || mic == Status::NotAsked;
    // Like Skydive, the microphone is open from the start; ⌥D mutes it.
    // Before the person allows it, starting it would raise macOS's prompt
    // over the settings window; it starts once they allow it there.
    let wants_voice = !matches!(
        std::env::var("LETMEDIVE_VOICE").as_deref(),
        Ok("0" | "off" | "false")
    );
    let mut listening = wants_voice && mic == Status::Granted;
    if listening {
        ear::start(ear_tx.clone());
    }
    let http = reqwest::Client::new();
    let cmd = agent::spawn_controller(rt.handle(), ev_tx, takeover);

    gpui_platform::application().run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        // ⌥Space opens the panel, ⌥D mutes or opens the microphone, ⌥Esc
        // stops the agent, from any app.
        let toggle = HotKey::new(Some(Modifiers::ALT), Code::Space);
        let mic = HotKey::new(Some(Modifiers::ALT), Code::KeyD);
        let stop = HotKey::new(Some(Modifiers::ALT), Code::Escape);
        match GlobalHotKeyManager::new() {
            Ok(manager) => {
                for hk in [toggle, mic, stop] {
                    if let Err(e) = manager.register(hk) {
                        log::warn!("hotkey {hk:?}: {e}");
                    }
                }
                Box::leak(Box::new(manager));
                let hint = hint.clone();
                GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                    if e.state != HotKeyState::Pressed {
                        return;
                    }
                    if e.id == toggle.id() {
                        if let Some((pid, _)) = ax::focused_app().filter(|(pid, _)| *pid != me) {
                            *hint.lock().unwrap() = Some(pid);
                        }
                        let _ = key_tx.try_send(Msg::Toggle);
                    } else if e.id == mic.id() {
                        let _ = key_tx.try_send(Msg::Mic);
                    } else if e.id == stop.id() {
                        let _ = key_tx.try_send(Msg::Stop);
                    }
                }));
            }
            Err(e) => log::warn!("global hotkeys unavailable: {e}"),
        }

        let display = cx.primary_display().expect("a display");
        let visible = display.visible_bounds();
        // Top center, just under the menu bar, like Skydive. The agent
        // still reaches toolbars under it: screenshots leave Letmedive's
        // windows out, and its clicks pass through them (see
        // `mac::input::pass_through`).
        let panel_size = size(px(panel::SIZE.0 as f32), px(panel::SIZE.1 as f32));
        let panel_origin = point(
            visible.center().x - panel_size.width / 2.,
            visible.origin.y + px(4.),
        );

        let overlay_window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(display.bounds())),
                titlebar: None,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: Some(display.id()),
                window_background: WindowBackgroundAppearance::Transparent,
                // The overlay is never the focused window; without this GPUI
                // caps it at about 30 fps and the cursor stutters.
                inactive_frame_interval: None,
                low_power_frame_interval: None,
                ..Default::default()
            },
            |_, cx| cx.new(|_| Overlay::new()),
        );
        let panel_cmd = cmd.clone();
        let panel_hint = hint.clone();
        let panel_window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    panel_origin,
                    panel_size,
                ))),
                titlebar: None,
                focus: true,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: Some(display.id()),
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| Panel::new(panel_cmd, panel_msgs, panel_hint, window, cx))
            },
        );

        cx.spawn(async move |cx| {
            let overlay = overlay_window.await?;
            let panel = panel_window.await?;
            if let Some(ns) = overlay.update(cx, |_, window, _| native::ns_window(window))? {
                native::make_overlay(&ns);
            }
            let focus_panel = |cx: &mut gpui::AsyncApp| {
                cx.update(|cx| cx.activate(true));
                panel.update(cx, |p, window, cx| {
                    native::keep_visible(window);
                    window.activate_window();
                    p.open_input(window, cx);
                })
            };
            focus_panel(cx)?;

            let mut bubble: Option<gpui::WindowHandle<bubble::Bubble>> = None;
            // Bubbles shown so far, so a timer only closes its own bubble.
            let mut shown = 0u64;
            // The current run showed a message, so its result needn't be.
            let mut said = false;
            // Just below the bar: where results, the review card, and the
            // settings card sit, centered, with their top edge here.
            let bubble_home = (
                f64::from(panel_origin.x + panel_size.width / 2.),
                f64::from(panel_origin.y + panel_size.height) - 4.0,
            );
            let mut settings_window: Option<gpui::WindowHandle<settings::Settings>> = None;
            if onboard {
                let _ = heard_tx.try_send(Msg::Settings(settings::Page::Permissions));
            }
            let mut review: Option<gpui::WindowHandle<review::Review>> = None;
            let mut card: Option<gpui::WindowHandle<instructions::Instructions>> = None;
            let mut closers: Vec<CloseButton> = Vec::new();
            {
                let tx = heard_tx.clone();
                rt.spawn(async move {
                    while tx.send(Msg::Hover).await.is_ok() {
                        tokio::time::sleep(std::time::Duration::from_millis(90)).await;
                    }
                });
            }

            let mut messages = std::pin::pin!(futures_util::stream::select(
                ev_rx.map(Msg::Agent),
                futures_util::stream::select(key_rx, ear_rx.map(Msg::Ear)),
            ));
            while let Some(msg) = messages.next().await {
                match msg {
                    Msg::Agent(event) => {
                        if let AgentEvent::Timing { step, observe_ms, ttft_ms, model_ms, act_ms } = &event {
                            log::info!(
                                "step {step}: observe {observe_ms} ms, first token {ttft_ms:?} ms, model {model_ms} ms, act {act_ms} ms"
                            );
                        }
                        let _ = panel.update(cx, |p, window, cx| p.apply(&event, window, cx));
                        let _ = overlay.update(cx, |o, window, cx| o.apply(&event, window, cx));
                        // A message to show: the agent's own, or the result
                        // of a run that said nothing, just above the bar.
                        match &event {
                            AgentEvent::Draw { id, .. } => {
                                let msgs = heard_tx.clone();
                                let opened = overlay.update(cx, |o, _, cx| {
                                    let d = o.drawings.iter().find(|d| d.id == *id)?;
                                    Some((d.bounds(), drawing::open_closer(cx, d, msgs)?))
                                });
                                if let Ok(Some((area, task))) = opened
                                    && let Ok(window) = task.await
                                {
                                    let _ = window.update(cx, |_, w, _| {
                                        native::keep_visible(w);
                                        native::set_shown(w, false);
                                    });
                                    closers.push(CloseButton { id: *id, area, window, shown: false });
                                }
                            }
                            AgentEvent::Clear { ids } => {
                                closers.retain(|c| {
                                    let keep = !ids.is_empty() && !ids.contains(&c.id);
                                    if !keep {
                                        let _ = c.window.update(cx, |_, w, _| w.remove_window());
                                    }
                                    keep
                                });
                            }
                            AgentEvent::Review { action, seconds } => {
                                close_window(cx, &mut review);
                                let msgs = heard_tx.clone();
                                if let Some(task) = cx.update(|cx| {
                                    review::open(cx, bubble_home.0, bubble_home.1, action, *seconds, msgs)
                                }) {
                                    review = task.await.ok();
                                    if let Some(r) = review {
                                        let _ = r.update(cx, |_, w, _| native::keep_visible(w));
                                    }
                                }
                            }
                            AgentEvent::ReviewDone => close_window(cx, &mut review),
                            AgentEvent::Finished { .. } => {
                                close_window(cx, &mut review);
                                // The agent may have saved a new instruction.
                                if let Some(c) = card {
                                    let _ = c.update(cx, |c, _, cx| c.reload(cx));
                                }
                            }
                            // The card takes the keyboard; the agent needs it.
                            AgentEvent::Started { .. } => close_window(cx, &mut card),
                            _ => {}
                        }
                        let show = match &event {
                            AgentEvent::Started { .. } => {
                                said = false;
                                close_window(cx, &mut bubble);
                                None
                            }
                            AgentEvent::Bubble { x, y, text, light, background, text_color } => {
                                said = true;
                                Some((*x, *y, text.clone(), false, *light, background.clone(), text_color.clone()))
                            }
                            // A task begun on the first words can end before
                            // the person does; its result would talk over them.
                            AgentEvent::Finished { ok, summary }
                                if !said
                                    && !panel.update(cx, |p, _, _| p.mid_phrase()).unwrap_or(false) =>
                            Some((
                                bubble_home.0,
                                bubble_home.1,
                                if *ok { summary.clone() } else { format!("⚠ {summary}") },
                                true,
                                true,
                                None,
                                None,
                            )),
                            _ => None,
                        };
                        if let Some((x, y, text, caption, light, bg, fg)) = show {
                            close_window(cx, &mut bubble);
                            if let Some(task) = cx.update(|cx| {
                                bubble::open(cx, x, y, &text, caption, light, bg.as_deref(), fg.as_deref())
                            }) {
                                bubble = task.await.ok();
                                if let Some(b) = bubble {
                                    let _ = b.update(cx, |_, window, _| native::keep_visible(window));
                                }
                                shown += 1;
                                let (tx, n) = (heard_tx.clone(), shown);
                                rt.spawn(async move {
                                    tokio::time::sleep(bubble::LIFETIME).await;
                                    let _ = tx.send(Msg::Expire(n)).await;
                                });
                            }
                        }
                    }
                    Msg::Dismiss => close_window(cx, &mut bubble),
                    Msg::Expire(n) => {
                        if n == shown {
                            close_window(cx, &mut bubble);
                        }
                    }
                    Msg::CancelReview => {
                        let _ = cmd.send(Command::Cancel);
                    }
                    Msg::Approve => {
                        let _ = cmd.send(Command::Approve);
                    }
                    Msg::Erase(id) => {
                        let _ = overlay.update(cx, |o, _, cx| {
                            o.clear(&[id]);
                            cx.notify();
                        });
                        closers.retain(|c| {
                            if c.id == id {
                                let _ = c.window.update(cx, |_, w, _| w.remove_window());
                            }
                            c.id != id
                        });
                    }
                    Msg::Hover => {
                        if closers.is_empty() {
                            continue;
                        }
                        let Some((px_, py_)) = crate::mac::input::cursor_location() else {
                            continue;
                        };
                        // A margin, so the × at the corner stays while you reach it.
                        let pad = f64::from(drawing::CLOSER_SIZE);
                        for c in &mut closers {
                            let (l, t, r, b) = c.area;
                            let over = px_ > l - pad && px_ < r + pad && py_ > t - pad && py_ < b + pad;
                            if over != c.shown {
                                c.shown = over;
                                let _ = c.window.update(cx, |_, w, _| native::set_shown(w, over));
                            }
                        }
                    }
                    Msg::Ear(event) => {
                        match &event {
                            EarEvent::Engine { name } => log::info!("listening with {name}"),
                            EarEvent::Note { msg } => log::info!("ear: {msg}"),
                            EarEvent::Error { msg } => log::warn!("ear: {msg}"),
                            EarEvent::Utterance { wav, partial, .. } => log::info!(
                                "heard {} ({} KB), transcribing",
                                if *partial { "the phrase so far" } else { "a phrase" },
                                wav.len() * 3 / 4 / 1024
                            ),
                            EarEvent::Final { text } => log::info!("heard: {text:?}"),
                            _ => {}
                        }
                        if let EarEvent::Utterance { wav, phrase, partial, k } = &event {
                            let which = Heard { phrase: *phrase, partial: *partial, k: *k };
                            let (http, wav, tx) = (http.clone(), wav.clone(), heard_tx.clone());
                            rt.spawn(async move {
                                let text = match agent::load_config() {
                                    Ok(cfg) => stt::transcribe(&http, &cfg, &wav).await,
                                    Err(e) => Err(e),
                                };
                                let text = text
                                    .inspect_err(|e| log::warn!("transcriber: {e:#}"))
                                    .ok();
                                let _ = tx.send(Msg::Heard(text, which)).await;
                            });
                        }
                        let _ = panel.update(cx, |p, _, cx| p.ear(&event, cx));
                    }
                    Msg::Heard(text, which) => {
                        log::info!(
                            "transcribed{}: {text:?}",
                            if which.partial { " so far" } else { "" }
                        );
                        let _ = panel.update(cx, |p, _, cx| p.heard(text, which, cx));
                    }
                    Msg::Mic => {
                        listening = !listening;
                        if listening {
                            ear::start(ear_tx.clone());
                        } else {
                            ear::stop();
                        }
                    }
                    Msg::Instructions => {
                        if card.is_some() {
                            close_window(cx, &mut card);
                            continue;
                        }
                        let msgs = heard_tx.clone();
                        if let Some(task) = cx.update(|cx| {
                            instructions::open(cx, bubble_home.0, bubble_home.1, msgs)
                        }) {
                            card = task.await.ok();
                            if let Some(c) = card {
                                cx.update(|cx| cx.activate(true));
                                let _ = c.update(cx, |c, w, cx| {
                                    native::keep_visible(w);
                                    c.focus(w, cx);
                                });
                            }
                        }
                    }
                    Msg::InstructionsResized(count) => {
                        let ns = card.and_then(|c| c.update(cx, |_, w, _| native::ns_window(w)).ok().flatten());
                        if let Some(ns) = ns {
                            native::set_height(&ns, f64::from(instructions::height(count)));
                        }
                    }
                    Msg::Settings(page) => {
                        // The card would sit over the window's spot; it has a link here.
                        close_window(cx, &mut card);
                        let shown = settings_window.is_some_and(|w| {
                            w.update(cx, |s, window, cx| s.show(page, window, cx)).is_ok()
                        });
                        if !shown {
                            let msgs = heard_tx.clone();
                            let task = cx.update(|cx| settings::open(cx, page, rt.handle().clone(), msgs));
                            settings_window = task.await.ok();
                        }
                        cx.update(|cx| cx.activate(true));
                    }
                    Msg::MicAllowed => {
                        if wants_voice && !listening {
                            listening = true;
                            ear::start(ear_tx.clone());
                        }
                    }
                    Msg::Toggle => {
                        let _ = focus_panel(cx);
                    }
                    Msg::Stop => {
                        let _ = cmd.send(Command::Stop);
                    }
                }
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    });
}

fn close_window<V: 'static>(cx: &mut gpui::AsyncApp, handle: &mut Option<gpui::WindowHandle<V>>) {
    if let Some(b) = handle.take() {
        let _ = b.update(cx, |_, window, _| window.remove_window());
    }
}
