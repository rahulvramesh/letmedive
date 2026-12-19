//! Synthetic mouse and keyboard input through Quartz events.
//!
//! Letmedive has its own on-screen cursor (drawn by the overlay), so it only
//! borrows the real pointer for the few milliseconds a click, scroll, or drag
//! needs, then puts it back where the person left it. Every event we post
//! carries [`AGENT_TAG`] so the Esc watcher can tell it from the person's input.

use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;

/// "LMD" — marks events Letmedive synthesized.
pub const AGENT_TAG: i64 = 0x4C4D44;

/// Until when the real pointer is moving because of us. The takeover watcher
/// ignores pointer movement during this window.
static BUSY_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

fn mark_busy(for_ms: u64) {
    *BUSY_UNTIL.lock().unwrap() = Some(Instant::now() + Duration::from_millis(for_ms));
}

pub fn pointer_busy() -> bool {
    BUSY_UNTIL
        .lock()
        .unwrap()
        .is_some_and(|t| Instant::now() < t)
}

fn source() -> Result<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| anyhow!("CGEventSource failed"))
}

fn post(event: CGEvent) {
    event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, AGENT_TAG);
    event.post(CGEventTapLocation::HID);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(str::to_ascii_lowercase).as_deref() {
            Some("right") => Button::Right,
            Some("middle") | Some("center") => Button::Middle,
            _ => Button::Left,
        }
    }

    fn events(self) -> (CGEventType, CGEventType, CGMouseButton) {
        match self {
            Button::Left => (
                CGEventType::LeftMouseDown,
                CGEventType::LeftMouseUp,
                CGMouseButton::Left,
            ),
            Button::Right => (
                CGEventType::RightMouseDown,
                CGEventType::RightMouseUp,
                CGMouseButton::Right,
            ),
            Button::Middle => (
                CGEventType::OtherMouseDown,
                CGEventType::OtherMouseUp,
                CGMouseButton::Center,
            ),
        }
    }
}

/// The real pointer position in global points.
pub fn cursor_location() -> Option<(f64, f64)> {
    let e = CGEvent::new(source().ok()?).ok()?;
    let p = e.location();
    Some((p.x, p.y))
}

fn mouse(kind: CGEventType, at: (f64, f64), button: CGMouseButton) -> Result<CGEvent> {
    CGEvent::new_mouse_event(source()?, kind, CGPoint::new(at.0, at.1), button)
        .map_err(|_| anyhow!("mouse event"))
}

/// Letmedive's own windows (the bar, bubbles, cards) let the agent's clicks
/// through to the app below. The agent never sees them, since screenshots
/// leave them out, so a click it aims at a toolbar under the bar must land
/// on the toolbar. Quartz events go to whichever window is on top, so each
/// borrowed click makes those windows ignore the mouse for its duration.
pub mod pass_through {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplication, NSWindow};

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_sync_f(
            queue: *const c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
        fn pthread_main_np() -> i32;
    }

    /// Only the app has windows and a main run loop to run on; the
    /// terminal modes block the main thread.
    static ENABLED: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static HELD: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
    }

    pub fn enable() {
        ENABLED.store(true, Ordering::Relaxed);
    }

    extern "C" fn hold(_: *mut c_void) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        HELD.with_borrow_mut(|held| {
            for w in app.windows().iter() {
                if w.isVisible() && !w.ignoresMouseEvents() {
                    w.setIgnoresMouseEvents(true);
                    held.push(w);
                }
            }
        });
    }

    extern "C" fn release(_: *mut c_void) {
        HELD.with_borrow_mut(|held| {
            for w in held.drain(..) {
                w.setIgnoresMouseEvents(false);
            }
        });
    }

    /// `true` before the agent's pointer events, `false` after them.
    pub fn set(on: bool) {
        if !ENABLED.load(Ordering::Relaxed) || unsafe { pthread_main_np() } != 0 {
            return;
        }
        let work = if on { hold } else { release };
        unsafe { dispatch_sync_f(&raw const _dispatch_main_q, std::ptr::null_mut(), work) };
    }
}

/// Run `f` with the real pointer at `at`, then return the pointer to the person.
fn with_pointer_at<T>(at: (f64, f64), f: impl FnOnce() -> Result<T>) -> Result<T> {
    let home = cursor_location();
    mark_busy(400);
    let moved = mouse(CGEventType::MouseMoved, at, CGMouseButton::Left)?;
    pass_through::set(true);
    post(moved);
    let result = f();
    sleep(Duration::from_millis(20));
    if let Some((x, y)) = home {
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x, y));
        // Without this, the person's mouse feels frozen for a moment after a warp.
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
    }
    mark_busy(150);
    pass_through::set(false);
    result
}

pub fn click(x: f64, y: f64, button: Button, count: u32) -> Result<()> {
    with_pointer_at((x, y), || {
        let (down, up, b) = button.events();
        for n in 1..=count.clamp(1, 3) {
            for kind in [down, up] {
                let e = mouse(kind, (x, y), b)?;
                e.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, n as i64);
                post(e);
            }
        }
        Ok(())
    })
}

pub fn drag(from: (f64, f64), to: (f64, f64)) -> Result<()> {
    with_pointer_at(from, || {
        post(mouse(
            CGEventType::LeftMouseDown,
            from,
            CGMouseButton::Left,
        )?);
        let steps = 16;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            post(mouse(
                CGEventType::LeftMouseDragged,
                p,
                CGMouseButton::Left,
            )?);
            mark_busy(400);
            sleep(Duration::from_millis(8));
        }
        post(mouse(CGEventType::LeftMouseUp, to, CGMouseButton::Left)?);
        Ok(())
    })
}

/// Scroll the content under a point. Positive `dy` scrolls content down.
pub fn scroll(x: f64, y: f64, dx: i32, dy: i32) -> Result<()> {
    with_pointer_at((x, y), || {
        // Several smaller wheel events feel natural to apps that animate scrolling.
        let steps = 6;
        for _ in 0..steps {
            let e = CGEvent::new_scroll_event(
                source()?,
                ScrollEventUnit::PIXEL,
                2,
                -dy / steps,
                -dx / steps,
                0,
            )
            .map_err(|_| anyhow!("scroll event"))?;
            post(e);
            sleep(Duration::from_millis(6));
        }
        Ok(())
    })
}

/// Type literal text. Uses Unicode key events, so any character works
/// regardless of the keyboard layout; newlines and tabs press Return/Tab.
pub fn type_text(text: &str) -> Result<()> {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            tap_key(KEY_RETURN, CGEventFlags::CGEventFlagNull)?;
        }
        for (j, part) in line.split('\t').enumerate() {
            if j > 0 {
                tap_key(KEY_TAB, CGEventFlags::CGEventFlagNull)?;
            }
            let units: Vec<u16> = part.encode_utf16().collect();
            for chunk in units.chunks(16) {
                for down in [true, false] {
                    let e = CGEvent::new_keyboard_event(source()?, 0, down)
                        .map_err(|_| anyhow!("key event"))?;
                    e.set_flags(CGEventFlags::CGEventFlagNull);
                    e.set_string_from_utf16_unchecked(chunk);
                    post(e);
                }
                sleep(Duration::from_millis(4));
            }
        }
    }
    Ok(())
}

const KEY_RETURN: u16 = 36;
const KEY_TAB: u16 = 48;

fn tap_key(code: u16, flags: CGEventFlags) -> Result<()> {
    for down in [true, false] {
        let e =
            CGEvent::new_keyboard_event(source()?, code, down).map_err(|_| anyhow!("key event"))?;
        e.set_flags(flags);
        post(e);
    }
    Ok(())
}

/// Press a key or combination in xdotool syntax: "Return", "super+l",
/// "ctrl+shift+Tab", "cmd+Down", "a", "KP_0".
pub fn press_key(combo: &str) -> Result<()> {
    let mut flags = CGEventFlags::CGEventFlagNull;
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let Some((key, mods)) = parts.split_last() else {
        bail!("empty key")
    };
    for m in mods {
        flags |= match m.to_ascii_lowercase().as_str() {
            "super" | "cmd" | "command" | "meta" | "win" => CGEventFlags::CGEventFlagCommand,
            "ctrl" | "control" => CGEventFlags::CGEventFlagControl,
            "alt" | "option" | "opt" => CGEventFlags::CGEventFlagAlternate,
            "shift" => CGEventFlags::CGEventFlagShift,
            "fn" => CGEventFlags::CGEventFlagSecondaryFn,
            other => bail!("unknown modifier {other:?} in {combo:?}"),
        };
    }
    let code = keycode(key).ok_or_else(|| anyhow!("unknown key {key:?} in {combo:?}"))?;
    if key.len() == 1 && key.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        flags |= CGEventFlags::CGEventFlagShift;
    }
    tap_key(code, flags)
}

fn keycode(key: &str) -> Option<u16> {
    let lower = key.to_ascii_lowercase();
    let code = match lower.as_str() {
        "return" | "enter" => 36,
        "kp_enter" => 76,
        "tab" => 48,
        "space" => 49,
        "backspace" | "back_space" => 51,
        "delete" | "forwarddelete" => 117,
        "escape" | "esc" => 53,
        "home" => 115,
        "end" => 119,
        "page_up" | "pageup" | "prior" => 116,
        "page_down" | "pagedown" | "next" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "minus" => 27,
        "equal" | "plus" => 24,
        "comma" => 43,
        "period" => 47,
        "slash" => 44,
        "semicolon" => 41,
        "apostrophe" => 39,
        "grave" => 50,
        "backslash" => 42,
        "bracketleft" => 33,
        "bracketright" => 30,
        k if k.starts_with("kp_") => match &k[3..] {
            "0" => 82,
            "1" => 83,
            "2" => 84,
            "3" => 85,
            "4" => 86,
            "5" => 87,
            "6" => 88,
            "7" => 89,
            "8" => 91,
            "9" => 92,
            "decimal" => 65,
            "add" => 69,
            "subtract" => 78,
            "multiply" => 67,
            "divide" => 75,
            _ => return None,
        },
        k if k.chars().count() == 1 => return char_keycode(k.chars().next()?),
        _ => return None,
    };
    Some(code)
}

fn char_keycode(c: char) -> Option<u16> {
    Some(match c {
        'a' => 0,
        's' => 1,
        'd' => 2,
        'f' => 3,
        'h' => 4,
        'g' => 5,
        'z' => 6,
        'x' => 7,
        'c' => 8,
        'v' => 9,
        'b' => 11,
        'q' => 12,
        'w' => 13,
        'e' => 14,
        'r' => 15,
        'y' => 16,
        't' => 17,
        '1' => 18,
        '2' => 19,
        '3' => 20,
        '4' => 21,
        '6' => 22,
        '5' => 23,
        '=' => 24,
        '9' => 25,
        '7' => 26,
        '-' => 27,
        '8' => 28,
        '0' => 29,
        ']' => 30,
        'o' => 31,
        'u' => 32,
        '[' => 33,
        'i' => 34,
        'p' => 35,
        'l' => 37,
        'j' => 38,
        '\'' => 39,
        'k' => 40,
        ';' => 41,
        '\\' => 42,
        ',' => 43,
        '/' => 44,
        'n' => 45,
        'm' => 46,
        '.' => 47,
        '`' => 50,
        ' ' => 49,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::keycode;

    #[test]
    fn xdotool_names_map_to_mac_keycodes() {
        assert_eq!(keycode("Return"), Some(36));
        assert_eq!(keycode("KP_Enter"), Some(76));
        assert_eq!(keycode("KP_8"), Some(91));
        assert_eq!(keycode("L"), Some(37));
        assert_eq!(keycode("Page_Down"), Some(121));
        assert_eq!(keycode("nope"), None);
    }
}
