//! Watches for the person taking control back. Moving the mouse or typing
//! pauses the agent until they have been still for a moment (see
//! [`person_active`]); pressing Esc twice within a second stops it.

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
}

/// When the person last moved the mouse or typed outside Letmedive.
static PERSON_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// How long the person must be still before the agent carries on.
const STILL_FOR: Duration = Duration::from_millis(1200);

/// The person is using the mouse or keyboard, so the agent should wait.
pub fn person_active() -> bool {
    PERSON_AT
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < STILL_FOR)
}

/// Forget recent activity, such as the person reaching for a Letmedive
/// button, so it doesn't pause what comes next.
pub fn forget_person() {
    *PERSON_AT.lock().unwrap() = None;
}

fn saw_person() {
    *PERSON_AT.lock().unwrap() = Some(Instant::now());
}

const KEY_ESCAPE: i64 = 53;
/// Pointer movement within one 40 ms poll that counts as the person moving it.
const TAKEOVER_DISTANCE: f64 = 3.0;

pub fn start(tx: tokio::sync::mpsc::UnboundedSender<UserSignal>) {
    let me = std::process::id() as i64;
    std::thread::Builder::new()
        .name("takeover-monitor".into())
        .spawn(move || {
            // Letmedive draws its own cursor and only borrows the real pointer
            // for a moment per click, so any pointer movement outside those
            // moments is the person. Polling needs no permission, unlike a tap.
            let mut last: Option<(f64, f64)> = None;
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
                if moved {
                    saw_person();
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
                    if !matches!(kind, CGEventType::KeyDown)
                        || event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA) == AGENT_TAG
                    {
                        return CallbackResult::Keep;
                    }
                    // Typing a request into Letmedive's own bar isn't taking over.
                    if event.get_integer_value_field(EventField::EVENT_TARGET_UNIX_PROCESS_ID) != me {
                        saw_person();
                    }
                    if event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) == KEY_ESCAPE {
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
                log::warn!("Esc-Esc stop and pausing while you type need Input Monitoring. Alt+Esc still stops, and moving the mouse still pauses.");
                return;
            };
            let Ok(source) = tap.mach_port().create_runloop_source(0) else { return };
            CFRunLoop::get_current().add_source(&source, unsafe { kCFRunLoopCommonModes });
            tap.enable();
            CFRunLoop::run_current();
        })
        .expect("spawn escape tap");
}
