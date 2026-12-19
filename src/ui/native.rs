//! AppKit tweaks GPUI doesn't expose: click-through windows and window levels.

use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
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

/// The panel stays up while the agent works in other apps, on every
/// Space, and where it is when macOS reveals the desktop.
#[allow(unused_unsafe)]
pub fn keep_visible(window: &gpui::Window) {
    with_ns_window(window, |w| unsafe {
        w.setHidesOnDeactivate(false);
        w.setHasShadow(false);
        w.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
    });
}

/// Change a window's height, keeping its top edge where it is (AppKit
/// frames start at the bottom left). Call outside GPUI updates of it.
#[allow(unused_unsafe)]
pub fn set_height(w: &NSWindow, height: f64) {
    unsafe {
        let mut frame = w.frame();
        frame.origin.y += frame.size.height - height;
        frame.size.height = height;
        w.setFrame_display(frame, true);
    }
}

/// Show or hide a window without closing it; hidden, it ignores the mouse.
#[allow(unused_unsafe)]
pub fn set_shown(window: &gpui::Window, shown: bool) {
    with_ns_window(window, |w| unsafe {
        w.setAlphaValue(if shown { 1.0 } else { 0.0 });
        w.setIgnoresMouseEvents(!shown);
    });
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
