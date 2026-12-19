//! The macOS permissions Letmedive needs: whether each is granted, asking
//! for it, and opening its pane in System Settings. The settings window's
//! Permissions page shows them and checks again every second.

use std::process::Command;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Accessibility,
    ScreenRecording,
    Microphone,
    InputMonitoring,
}

pub const ALL: [Permission; 4] = [
    Permission::Accessibility,
    Permission::ScreenRecording,
    Permission::Microphone,
    Permission::InputMonitoring,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Granted,
    /// macOS hasn't asked yet, so asking shows its own prompt.
    NotAsked,
    /// Turned off, or asked before: only System Settings can change it.
    Denied,
}

unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn ear_mic_status() -> i32;
    fn ear_mic_request();
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}
/// kIOHIDRequestTypeListenEvent
const LISTEN: u32 = 1;

impl Permission {
    pub fn title(self) -> &'static str {
        match self {
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "Screen Recording",
            Permission::Microphone => "Microphone",
            Permission::InputMonitoring => "Input Monitoring",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Permission::Accessibility => "Read what's on screen and press buttons for you",
            Permission::ScreenRecording => "See your screen while it works",
            Permission::Microphone => "Hear what you ask for out loud",
            Permission::InputMonitoring => "Stop when you press Esc twice, and pause when you type",
        }
    }

    /// Letmedive works without the optional ones, with less.
    pub fn required(self) -> bool {
        matches!(
            self,
            Permission::Accessibility | Permission::ScreenRecording
        )
    }

    pub fn status(self) -> Status {
        unsafe {
            match self {
                Permission::Accessibility if AXIsProcessTrusted() => Status::Granted,
                Permission::ScreenRecording if CGPreflightScreenCaptureAccess() => Status::Granted,
                // AVAuthorizationStatus: 0 not determined, 3 authorized.
                Permission::Microphone => match ear_mic_status() {
                    3 => Status::Granted,
                    0 => Status::NotAsked,
                    _ => Status::Denied,
                },
                // IOHIDAccessType: 0 granted, 2 unknown.
                Permission::InputMonitoring => match IOHIDCheckAccess(LISTEN) {
                    0 => Status::Granted,
                    2 => Status::NotAsked,
                    _ => Status::Denied,
                },
                // macOS doesn't say whether it asked these two before.
                _ => Status::NotAsked,
            }
        }
    }

    /// Asks macOS for the permission. The first time, macOS adds Letmedive
    /// to the list in System Settings, so the person only has to turn it on,
    /// and for most permissions shows its own prompt.
    pub fn request(self) {
        unsafe {
            match self {
                // Recent macOS adds the app to the list without showing
                // its prompt, so open the list too.
                Permission::Accessibility => {
                    crate::mac::ax::is_trusted(true);
                    self.open_settings();
                }
                Permission::ScreenRecording => {
                    CGRequestScreenCaptureAccess();
                }
                Permission::Microphone => ear_mic_request(),
                Permission::InputMonitoring => {
                    IOHIDRequestAccess(LISTEN);
                }
            }
        }
    }

    /// Forgets Letmedive's entry in this permission's list. An entry made
    /// for an earlier build signed with another certificate stays switched
    /// on in System Settings but no longer applies; after a reset, asking
    /// again adds an entry for this build.
    pub fn reset(self) {
        let service = match self {
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "ScreenCapture",
            Permission::Microphone => "Microphone",
            Permission::InputMonitoring => "ListenEvent",
        };
        let id = bundle_path().and_then(|app| {
            let out = Command::new("plutil")
                .args(["-extract", "CFBundleIdentifier", "raw"])
                .arg(app.join("Contents/Info.plist"))
                .output()
                .ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        });
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            return;
        };
        match Command::new("tccutil")
            .args(["reset", service, &id])
            .output()
        {
            Ok(out) if out.status.success() => log::info!("reset {service} for {id}"),
            Ok(out) => log::warn!("tccutil: {}", String::from_utf8_lossy(&out.stderr).trim()),
            Err(e) => log::warn!("tccutil: {e}"),
        }
    }

    /// Opens this permission's list in System Settings.
    pub fn open_settings(self) {
        let pane = match self {
            Permission::Accessibility => "Privacy_Accessibility",
            Permission::ScreenRecording => "Privacy_ScreenCapture",
            Permission::Microphone => "Privacy_Microphone",
            Permission::InputMonitoring => "Privacy_ListenEvent",
        };
        let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
        if let Err(e) = Command::new("open").arg(url).spawn() {
            log::warn!("opening System Settings: {e}");
        }
    }

    /// Granted now but not when Letmedive started: macOS applies Screen
    /// Recording and Input Monitoring only to apps launched after that.
    pub fn needs_restart(self) -> bool {
        let at_launch = launch_state();
        match self {
            Permission::ScreenRecording => !at_launch.0 && self.status() == Status::Granted,
            Permission::InputMonitoring => !at_launch.1 && self.status() == Status::Granted,
            _ => false,
        }
    }
}

/// Whether Screen Recording and Input Monitoring were granted at launch.
fn launch_state() -> (bool, bool) {
    static STATE: OnceLock<(bool, bool)> = OnceLock::new();
    *STATE.get_or_init(|| {
        (
            Permission::ScreenRecording.status() == Status::Granted,
            Permission::InputMonitoring.status() == Status::Granted,
        )
    })
}

/// Records what was granted at launch; call before anything can change it.
pub fn remember_launch_state() {
    launch_state();
}

/// The required permissions are all granted.
pub fn ready() -> bool {
    ALL.iter()
        .filter(|p| p.required())
        .all(|p| p.status() == Status::Granted)
}

/// Letmedive.app, when running from the bundle.
pub fn bundle_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(|p| p.to_path_buf())
}

/// Shows Letmedive.app in Finder, to drag into a System Settings list when
/// it's missing from it.
pub fn reveal_app() {
    if let Some(app) = bundle_path() {
        let _ = Command::new("open").arg("-R").arg(app).spawn();
    }
}

/// Opens a new copy of Letmedive once this one has quit.
pub fn relaunch() {
    if let Some(app) = bundle_path() {
        let _ = Command::new("/bin/sh")
            .args(["-c", "sleep 0.8; open \"$0\""])
            .arg(app)
            .spawn();
    }
}
