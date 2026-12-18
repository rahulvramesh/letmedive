//! AppKit tweaks GPUI doesn't expose: click-through windows and window levels.

use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

fn with_ns_window(window: &gpui::Window, f: impl FnOnce(&NSWindow)) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    if let Some(w) = view.window() {
        f(&w);
    }
}

/// The AppKit window behind a GPUI window. Change frames through it only
/// outside GPUI updates: GPUI drops resize notifications that arrive while it
/// is updating the same window, and then lays out at the old size.
pub fn ns_window(window: &gpui::Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return None;
    };
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

/// Full-screen, above everything, on every Space, and invisible to the mouse.
/// Borderless, so macOS doesn't push it below the menu bar.
#[allow(unused_unsafe)]
pub fn make_overlay(w: &NSWindow) {
    unsafe {
        w.setStyleMask(NSWindowStyleMask::Borderless);
        w.setIgnoresMouseEvents(true);
        w.setLevel(1000); // NSScreenSaverWindowLevel
        w.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        w.setHasShadow(false);
        w.setHidesOnDeactivate(false);
        if let Some(screen) = w.screen() {
            w.setFrame_display(screen.frame(), true);
        }
    }
}

/// The panel stays up while the agent works in other apps.
#[allow(unused_unsafe)]
pub fn keep_visible(window: &gpui::Window) {
    with_ns_window(window, |w| unsafe {
        w.setHidesOnDeactivate(false);
        w.setHasShadow(false);
    });
}

/// While the agent works, clicks on the panel's area go to the app beneath it.
#[allow(unused_unsafe)]
pub fn set_click_through(window: &gpui::Window, on: bool) {
    with_ns_window(window, |w| unsafe { w.setIgnoresMouseEvents(on) });
}

/// Give up keyboard focus without hiding, so the agent's keystrokes reach the
/// app it works in. A non-activating panel otherwise stays key even while
/// another app is frontmost.
#[allow(unused_unsafe)]
pub fn resign_key(window: &gpui::Window) {
    with_ns_window(window, |w| unsafe {
        if w.isKeyWindow() {
            w.orderOut(None);
            w.orderFrontRegardless();
        }
    });
}

/// Resize keeping the bottom edge and horizontal center fixed (AppKit frames
/// grow upward from their origin), animated.
#[allow(unused_unsafe)]
pub fn resize_bottom_center(w: &NSWindow, width: f64, height: f64) {
    let f = w.frame();
    let mid = f.origin.x + f.size.width / 2.0;
    let frame = NSRect::new(
        NSPoint::new(mid - width / 2.0, f.origin.y),
        NSSize::new(width, height),
    );
    unsafe { w.setFrame_display_animate(frame, true, true) };
}
