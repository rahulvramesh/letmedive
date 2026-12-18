//! The GPUI app: the command panel and the screen overlay, a global hotkey,
//! and the pump that feeds agent events into both.

mod bubble;
mod native;
mod overlay;
mod panel;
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
use overlay::Overlay;
use panel::Panel;

actions!(letmedive, [Quit]);

pub(crate) enum Msg {
    Agent(AgentEvent),
    Ear(EarEvent),
    /// The cloud transcriber's text for one phrase.
    Heard(Option<String>),
    Toggle,
    Mic,
    Stop,
    /// A new command: the last message bubble goes away.
    Dismiss,
    /// The bubble with this number timed out.
    Expire(u64),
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
    // Ask for every permission up front, so no prompt lands mid-task. The
    // microphone prompt comes from starting the ear below.
    ax::is_trusted(true);
    crate::mac::screen::request_access();
    // Like Skydive, the microphone is open from the start; ⌥D mutes it.
    let mut listening = !matches!(
        std::env::var("LETMEDIVE_VOICE").as_deref(),
        Ok("0" | "off" | "false")
    );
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
        // Bottom center, just above the Dock, so it never covers address bars
        // and toolbars the agent needs to see.
        let panel_size = size(px(panel::SIZE.0 as f32), px(panel::SIZE.1 as f32));
        let panel_origin = point(
            visible.center().x - panel_size.width / 2.,
            visible.origin.y + visible.size.height - panel_size.height - px(14.),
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
            let bubble_home = (
                f64::from(panel_origin.x + panel_size.width / 2.),
                f64::from(panel_origin.y) - 46.0,
            );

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
                        let show = match &event {
                            AgentEvent::Started { .. } => {
                                said = false;
                                close_bubble(cx, &mut bubble);
                                None
                            }
                            AgentEvent::Bubble { x, y, text, light } => {
                                said = true;
                                Some((*x, *y, text.clone(), *light))
                            }
                            AgentEvent::Finished { ok, summary } if !said => Some((
                                bubble_home.0,
                                bubble_home.1,
                                if *ok { summary.clone() } else { format!("⚠ {summary}") },
                                true,
                            )),
                            _ => None,
                        };
                        if let Some((x, y, text, light)) = show {
                            close_bubble(cx, &mut bubble);
                            if let Some(task) = cx.update(|cx| bubble::open(cx, x, y, &text, light))
                            {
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
                    Msg::Dismiss => close_bubble(cx, &mut bubble),
                    Msg::Expire(n) => {
                        if n == shown {
                            close_bubble(cx, &mut bubble);
                        }
                    }
                    Msg::Ear(event) => {
                        match &event {
                            EarEvent::Engine { name } => log::info!("listening with {name}"),
                            EarEvent::Note { msg } => log::info!("ear: {msg}"),
                            EarEvent::Error { msg } => log::warn!("ear: {msg}"),
                            EarEvent::Utterance { wav } => {
                                log::info!("heard a phrase ({} KB), transcribing", wav.len() * 3 / 4 / 1024)
                            }
                            EarEvent::Final { text } => log::info!("heard: {text:?}"),
                            _ => {}
                        }
                        if let EarEvent::Utterance { wav, .. } = &event {
                            let (http, wav, tx) = (http.clone(), wav.clone(), heard_tx.clone());
                            rt.spawn(async move {
                                let text = match agent::load_config() {
                                    Ok(cfg) => stt::transcribe(&http, &cfg, &wav).await,
                                    Err(e) => Err(e),
                                };
                                let text = text
                                    .inspect_err(|e| log::warn!("transcriber: {e:#}"))
                                    .ok();
                                let _ = tx.send(Msg::Heard(text)).await;
                            });
                        }
                        let _ = panel.update(cx, |p, window, cx| p.ear(&event, window, cx));
                    }
                    Msg::Heard(text) => {
                        log::info!("transcribed: {text:?}");
                        let _ = panel.update(cx, |p, window, cx| p.heard(text, window, cx));
                    }
                    Msg::Mic => {
                        listening = !listening;
                        if listening {
                            ear::start(ear_tx.clone());
                        } else {
                            ear::stop();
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

fn close_bubble(cx: &mut gpui::AsyncApp, bubble: &mut Option<gpui::WindowHandle<bubble::Bubble>>) {
    if let Some(b) = bubble.take() {
        let _ = b.update(cx, |_, window, _| window.remove_window());
    }
}
