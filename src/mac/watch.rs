//! Watches for the person taking control back: moving the mouse, or pressing
//! Esc twice within a second.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use core_foundation::runloop::{CFRunLoop, kCFRunLoopCommonModes};
use core_graphics::event::{
    CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};

use super::input::{self, AGENT_TAG};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserSignal {
    EscapeTwice,
    MouseTakeover,
}

const KEY_ESCAPE: i64 = 53;
/// Pointer movement within one 40 ms poll that counts as the person moving it.
const TAKEOVER_DISTANCE: f64 = 3.0;

pub fn start(tx: tokio::sync::mpsc::UnboundedSender<UserSignal>) {
    let mouse_tx = tx.clone();
    std::thread::Builder::new()
        .name("takeover-monitor".into())
        .spawn(move || {
            // Letmedive draws its own cursor and only borrows the real pointer
            // for a moment per click, so any pointer movement outside those
            // moments is the person. Polling needs no permission, unlike a tap.
            let mut last: Option<(f64, f64)> = None;
            let mut reported: Option<Instant> = None;
            loop {
                std::thread::sleep(Duration::from_millis(40));
                if input::pointer_busy() {
                    last = None;
                    continue;
                }
                let now = input::cursor_location();
                let moved = match (last, now) {
                    (Some(a), Some(b)) => {
                        ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt() > TAKEOVER_DISTANCE
                    }
                    _ => false,
                };
                last = now;
                if moved && reported.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                    reported = Some(Instant::now());
                    if mouse_tx.send(UserSignal::MouseTakeover).is_err() {
                        return;
                    }
                }
            }
        })
        .expect("spawn takeover monitor");

    std::thread::Builder::new()
        .name("escape-tap".into())
        .spawn(move || {
            let last_escape: Mutex<Option<Instant>> = Mutex::new(None);
            let tap = CGEventTap::new(
                CGEventTapLocation::Session,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::ListenOnly,
                vec![CGEventType::KeyDown],
                move |_, kind, event| {
                    if matches!(kind, CGEventType::KeyDown)
                        && event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) == KEY_ESCAPE
                        && event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA) != AGENT_TAG
                    {
                        let mut last = last_escape.lock().unwrap();
                        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                            *last = None;
                            let _ = tx.send(UserSignal::EscapeTwice);
                        } else {
                            *last = Some(Instant::now());
                        }
                    }
                    CallbackResult::Keep
                },
            );
            let Ok(tap) = tap else {
                log::warn!("Esc-Esc stop unavailable: no event tap (grant Input Monitoring). Alt+Esc still stops.");
                return;
            };
            let Ok(source) = tap.mach_port().create_runloop_source(0) else { return };
            CFRunLoop::get_current().add_source(&source, unsafe { kCFRunLoopCommonModes });
            tap.enable();
            CFRunLoop::run_current();
        })
        .expect("spawn escape tap");
}
