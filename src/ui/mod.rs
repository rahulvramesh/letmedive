//! The GPUI app: the command panel and the screen overlay, a global hotkey,
//! and the pump that feeds agent events into both.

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

use crate::agent::{self, AgentEvent, Command};
use crate::mac::ax;
use overlay::Overlay;
use panel::Panel;

actions!(letmedive, [Quit]);

enum Msg {
    Agent(AgentEvent),
    Toggle,
    Stop,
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
    let takeover = std::env::var_os("LETMEDIVE_NO_TAKEOVER").is_none();
    let cmd = agent::spawn_controller(rt.handle(), ev_tx, takeover);

    gpui_platform::application().run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        // ⌥Space opens the panel, ⌥Esc stops the agent, from any app.
        let toggle = HotKey::new(Some(Modifiers::ALT), Code::Space);
        let stop = HotKey::new(Some(Modifiers::ALT), Code::Escape);
        match GlobalHotKeyManager::new() {
            Ok(manager) => {
                for hk in [toggle, stop] {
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
        let panel_size = size(px(panel::IDLE_SIZE.0 as f32), px(panel::IDLE_SIZE.1 as f32));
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
            move |window, cx| cx.new(|cx| Panel::new(panel_cmd, panel_hint, window, cx)),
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

            let mut messages =
                std::pin::pin!(futures_util::stream::select(ev_rx.map(Msg::Agent), key_rx));
            while let Some(msg) = messages.next().await {
                match msg {
                    Msg::Agent(event) => {
                        let _ = panel.update(cx, |p, window, cx| p.apply(&event, window, cx));
                        let _ = overlay.update(cx, |o, window, cx| o.apply(&event, window, cx));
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
