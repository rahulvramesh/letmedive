//! Accessibility (AX) snapshot of the frontmost window: every visible,
//! interactive element with a short label and its on-screen frame.
//!
//! The model gets these as numbered targets ("[12] button \"Search\""), so it
//! can click by id instead of guessing pixels. One IPC round trip per element
//! (`AXUIElementCopyMultipleAttributeValues`) keeps a full snapshot fast.

use std::collections::HashSet;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFGetTypeID, CFType, CFTypeID, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::{CGPoint, CGSize};

type AXUIElementRef = CFTypeRef;
type AXError = i32;

const K_AX_VALUE_CGPOINT: u32 = 1;
const K_AX_VALUE_CGSIZE: u32 = 2;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        el: AXUIElementRef,
        attr: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyMultipleAttributeValues(
        el: AXUIElementRef,
        attributes: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        el: AXUIElementRef,
        attr: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementPerformAction(el: AXUIElementRef, action: CFStringRef) -> AXError;
    fn AXUIElementSetMessagingTimeout(el: AXUIElementRef, timeout_seconds: f32) -> AXError;
    fn AXUIElementGetPid(el: AXUIElementRef, pid: *mut i32) -> AXError;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, the_type: u32, out: *mut c_void) -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}

/// Whether this process may use Accessibility. With `prompt`, macOS shows its
/// "allow in System Settings" dialog when it may not.
pub fn is_trusted(prompt: bool) -> bool {
    let key = CFString::new("AXTrustedCheckOptionPrompt");
    let dict =
        CFDictionary::from_CFType_pairs(&[(key.as_CFType(), CFBoolean::from(prompt).as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef()) }
}

/// An owned AXUIElement.
#[derive(Clone)]
pub struct AxElement(CFType);

impl AxElement {
    fn from_create(r: AXUIElementRef) -> Option<Self> {
        (!r.is_null()).then(|| AxElement(unsafe { CFType::wrap_under_create_rule(r) }))
    }

    fn raw(&self) -> AXUIElementRef {
        self.0.as_CFTypeRef()
    }

    pub fn application(pid: i32) -> Option<Self> {
        let app = Self::from_create(unsafe { AXUIElementCreateApplication(pid) })?;
        unsafe { AXUIElementSetMessagingTimeout(app.raw(), 0.6) };
        Some(app)
    }

    pub fn system_wide() -> Option<Self> {
        Self::from_create(unsafe { AXUIElementCreateSystemWide() })
    }

    pub fn attr(&self, name: &str) -> Option<CFType> {
        let name = CFString::new(name);
        let mut value: CFTypeRef = std::ptr::null();
        let err = unsafe {
            AXUIElementCopyAttributeValue(self.raw(), name.as_concrete_TypeRef(), &mut value)
        };
        (err == 0 && !value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) })
    }

    pub fn element_attr(&self, name: &str) -> Option<AxElement> {
        as_element(&self.attr(name)?)
    }

    pub fn set_bool(&self, name: &str, value: bool) -> bool {
        let name = CFString::new(name);
        let value = CFBoolean::from(value);
        unsafe {
            AXUIElementSetAttributeValue(
                self.raw(),
                name.as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            ) == 0
        }
    }

    pub fn perform(&self, action: &str) -> bool {
        let action = CFString::new(action);
        unsafe { AXUIElementPerformAction(self.raw(), action.as_concrete_TypeRef()) == 0 }
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        (unsafe { AXUIElementGetPid(self.raw(), &mut pid) } == 0).then_some(pid)
    }

    fn multiple(&self, names: &CFArray<CFString>) -> Option<Vec<Option<CFType>>> {
        let mut values: CFArrayRef = std::ptr::null();
        let err = unsafe {
            AXUIElementCopyMultipleAttributeValues(
                self.raw(),
                names.as_concrete_TypeRef(),
                0,
                &mut values,
            )
        };
        if err != 0 || values.is_null() {
            return None;
        }
        let values: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(values) };
        let ax_value_type = unsafe { AXValueGetTypeID() };
        Some(
            values
                .iter()
                .map(|v| {
                    let v = CFType::clone(&v);
                    // Missing attributes come back as an AXValue holding an AXError.
                    let is_error = v.type_of() == ax_value_type && ax_value_kind(&v) == Some(5);
                    (!is_error).then_some(v)
                })
                .collect(),
        )
    }
}

fn ax_value_kind(v: &CFType) -> Option<u32> {
    unsafe extern "C" {
        fn AXValueGetType(value: CFTypeRef) -> u32;
    }
    Some(unsafe { AXValueGetType(v.as_CFTypeRef()) })
}

fn as_element(v: &CFType) -> Option<AxElement> {
    (v.type_of() == unsafe { AXUIElementGetTypeID() }).then(|| AxElement(v.clone()))
}

fn as_string(v: &CFType) -> Option<String> {
    if let Some(s) = v.downcast::<CFString>() {
        let s = s.to_string();
        let s = s.trim();
        return (!s.is_empty()).then(|| s.to_string());
    }
    if let Some(n) = v.downcast::<CFNumber>() {
        return n.to_f64().map(|f| {
            if f.fract() == 0.0 {
                format!("{}", f as i64)
            } else {
                format!("{f:.2}")
            }
        });
    }
    None
}

fn as_bool(v: &CFType) -> Option<bool> {
    v.downcast::<CFBoolean>().map(bool::from)
}

fn as_point(v: &CFType) -> Option<CGPoint> {
    let mut p = CGPoint::new(0.0, 0.0);
    unsafe {
        AXValueGetValue(
            v.as_CFTypeRef(),
            K_AX_VALUE_CGPOINT,
            &mut p as *mut _ as *mut c_void,
        )
    }
    .then_some(p)
}

fn as_size(v: &CFType) -> Option<CGSize> {
    let mut s = CGSize::new(0.0, 0.0);
    unsafe {
        AXValueGetValue(
            v.as_CFTypeRef(),
            K_AX_VALUE_CGSIZE,
            &mut s as *mut _ as *mut c_void,
        )
    }
    .then_some(s)
}

fn as_children(v: &CFType) -> Vec<AxElement> {
    if CFGetTypeIDOf(v) != <CFArray<CFType> as TCFType>::type_id() {
        return Vec::new();
    }
    let arr: CFArray<CFType> =
        unsafe { CFArray::wrap_under_get_rule(v.as_CFTypeRef() as CFArrayRef) };
    arr.iter().filter_map(|c| as_element(&c)).collect()
}

#[allow(non_snake_case)]
fn CFGetTypeIDOf(v: &CFType) -> CFTypeID {
    unsafe { CFGetTypeID(v.as_CFTypeRef()) }
}

/// Rectangle in global screen points (origin at the top-left of the main display).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn to_grid(self, (x, y): (f64, f64)) -> (i64, i64) {
        (
            ((x - self.x) / self.w * 1000.0).round() as i64,
            ((y - self.y) / self.h * 1000.0).round() as i64,
        )
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

#[derive(Clone, Debug)]
pub struct Element {
    pub id: usize,
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub frame: Rect,
    pub focused: bool,
    pub enabled: bool,
    pub ax: AxElement,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub app_name: String,
    pub pid: i32,
    pub window_title: String,
    pub window_frame: Option<Rect>,
    pub elements: Vec<Element>,
    /// Visible static text, in reading order, for content the model may need to read.
    pub text: String,
    pub took: Duration,
}

impl std::fmt::Debug for AxElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AxElement")
    }
}

const ATTRS: [&str; 11] = [
    "AXRole",
    "AXSubrole",
    "AXTitle",
    "AXDescription",
    "AXValue",
    "AXPosition",
    "AXSize",
    "AXChildren",
    "AXEnabled",
    "AXFocused",
    "AXPlaceholderValue",
];

const INTERACTIVE: &[&str] = &[
    "AXButton",
    "AXLink",
    "AXTextField",
    "AXTextArea",
    "AXSearchField",
    "AXSecureTextField",
    "AXComboBox",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXMenuItem",
    "AXMenuBarItem",
    "AXTab",
    "AXSlider",
    "AXDisclosureTriangle",
    "AXIncrementor",
    "AXSwitch",
    "AXToggle",
    "AXColorWell",
    "AXDockItem",
];

fn short_role(role: &str, subrole: Option<&str>) -> String {
    if subrole == Some("AXSearchField") {
        return "search field".into();
    }
    if subrole == Some("AXTabButton") {
        return "tab".into();
    }
    let r = role.trim_start_matches("AX");
    let mut out = String::new();
    for (i, ch) in r.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.extend(ch.to_lowercase());
    }
    out
}

pub struct Limits {
    pub max_nodes: usize,
    pub max_elements: usize,
    pub max_text_chars: usize,
    pub budget: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_nodes: 6000,
            max_elements: 160,
            max_text_chars: 1800,
            budget: Duration::from_millis(350),
        }
    }
}

/// Chromium and Electron only build their web accessibility tree once asked.
fn wake_web_accessibility(app: &AxElement, pid: i32, woken: &mut HashSet<i32>) {
    if woken.insert(pid) {
        app.set_bool("AXManualAccessibility", true);
        app.set_bool("AXEnhancedUserInterface", true);
    }
}

pub struct AxReader {
    names: CFArray<CFString>,
    woken: HashSet<i32>,
}

impl Default for AxReader {
    fn default() -> Self {
        let names: Vec<CFString> = ATTRS.iter().map(|a| CFString::new(a)).collect();
        AxReader {
            names: CFArray::from_CFTypes(&names),
            woken: HashSet::new(),
        }
    }
}

impl AxReader {
    /// Snapshot the focused window of app `pid`. `screen` limits results to what is visible.
    pub fn snapshot(
        &mut self,
        pid: i32,
        app_name: &str,
        screen: Rect,
        limits: &Limits,
    ) -> Snapshot {
        let started = Instant::now();
        let mut snap = Snapshot {
            app_name: app_name.to_string(),
            pid,
            ..Default::default()
        };
        let Some(app) = AxElement::application(pid) else {
            return snap;
        };
        wake_web_accessibility(&app, pid, &mut self.woken);

        let window = app
            .element_attr("AXFocusedWindow")
            .or_else(|| app.element_attr("AXMainWindow"));
        let mut roots = Vec::new();
        if let Some(w) = &window {
            snap.window_title = w
                .attr("AXTitle")
                .as_ref()
                .and_then(as_string)
                .unwrap_or_default();
            let pos = w.attr("AXPosition").as_ref().and_then(as_point);
            let size = w.attr("AXSize").as_ref().and_then(as_size);
            if let (Some(p), Some(s)) = (pos, size) {
                snap.window_frame = Some(Rect {
                    x: p.x,
                    y: p.y,
                    w: s.width,
                    h: s.height,
                });
            }
            roots.push(w.clone());
        }

        let visible = snap.window_frame.map_or(screen, |w| {
            // Clip to the screen.
            let x0 = w.x.max(screen.x);
            let y0 = w.y.max(screen.y);
            let x1 = (w.x + w.w).min(screen.x + screen.w);
            let y1 = (w.y + w.h).min(screen.y + screen.h);
            Rect {
                x: x0,
                y: y0,
                w: (x1 - x0).max(0.0),
                h: (y1 - y0).max(0.0),
            }
        });

        let mut stack: Vec<(AxElement, usize)> = roots.into_iter().rev().map(|r| (r, 0)).collect();
        let mut seen_frames: HashSet<(i64, i64, i64, i64, String)> = HashSet::new();
        let mut visited = 0;
        let mut text = String::new();

        while let Some((el, depth)) = stack.pop() {
            visited += 1;
            if visited > limits.max_nodes || started.elapsed() > limits.budget {
                break;
            }
            let Some(vals) = el.multiple(&self.names) else {
                continue;
            };
            let get = |i: usize| vals.get(i).and_then(|v| v.as_ref());
            let role = get(0).and_then(as_string).unwrap_or_default();
            let subrole = get(1).and_then(as_string);
            let title = get(2).and_then(as_string);
            let desc = get(3).and_then(as_string);
            let value = get(4).and_then(as_string);
            let frame = match (get(5).and_then(as_point), get(6).and_then(as_size)) {
                (Some(p), Some(s)) => Some(Rect {
                    x: p.x,
                    y: p.y,
                    w: s.width,
                    h: s.height,
                }),
                _ => None,
            };
            let enabled = get(8).and_then(as_bool).unwrap_or(true);
            let focused = get(9).and_then(as_bool).unwrap_or(false);
            let placeholder = get(10).and_then(as_string);

            let on_screen =
                frame.is_some_and(|f| f.w >= 2.0 && f.h >= 2.0 && f.intersects(&visible));
            // Skip whole subtrees that are scrolled away (but keep frameless groups).
            if frame.is_some()
                && !on_screen
                && depth > 1
                && role != "AXScrollArea"
                && role != "AXWebArea"
            {
                continue;
            }

            if on_screen
                && INTERACTIVE.contains(&role.as_str())
                && snap.elements.len() < limits.max_elements
            {
                let f = frame.unwrap();
                let label = title
                    .clone()
                    .or_else(|| desc.clone())
                    .or_else(|| placeholder.clone())
                    .or_else(|| {
                        if role == "AXLink" || role == "AXButton" {
                            value.clone()
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default();
                let key = (
                    f.x as i64,
                    f.y as i64,
                    f.w as i64,
                    f.h as i64,
                    label.clone(),
                );
                if seen_frames.insert(key) {
                    let is_text_input = matches!(
                        role.as_str(),
                        "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox"
                    );
                    snap.elements.push(Element {
                        id: snap.elements.len() + 1,
                        role: short_role(&role, subrole.as_deref()),
                        label: crate::agent::llm::truncate(&label, 80),
                        value: if is_text_input {
                            value.clone().map(|v| crate::agent::llm::truncate(&v, 80))
                        } else {
                            None
                        },
                        frame: f,
                        focused,
                        enabled,
                        ax: el.clone(),
                    });
                }
            } else if on_screen
                && (role == "AXStaticText" || role == "AXHeading")
                && text.len() < limits.max_text_chars
            {
                if let Some(t) = value.as_ref().or(title.as_ref()).or(desc.as_ref()) {
                    if !text.ends_with(t.as_str()) {
                        if !text.is_empty() {
                            text.push_str(" · ");
                        }
                        text.push_str(t);
                    }
                }
            }

            if depth < 60 {
                if let Some(children) = get(7) {
                    for child in as_children(children).into_iter().rev() {
                        stack.push((child, depth + 1));
                    }
                }
            }
        }

        snap.text = crate::agent::llm::truncate(&text, limits.max_text_chars);
        snap.took = started.elapsed();
        snap
    }
}

/// The app that has keyboard focus: (pid, name). Falls back to the owner of
/// the frontmost normal window when the accessibility query fails.
pub fn focused_app() -> Option<(i32, String)> {
    let from_ax = AxElement::system_wide()
        .and_then(|s| s.element_attr("AXFocusedApplication"))
        .and_then(|app| {
            let pid = app.pid()?;
            let name = app
                .attr("AXTitle")
                .as_ref()
                .and_then(as_string)
                .unwrap_or_else(|| format!("pid {pid}"));
            Some((pid, name))
        });
    from_ax.or_else(frontmost_window_owner)
}

/// Owner of the frontmost on-screen window at the normal window layer, from
/// the window server's front-to-back list. Skips Letmedive's own windows.
fn frontmost_window_owner() -> Option<(i32, String)> {
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements,
        kCGWindowListOptionOnScreenOnly,
    };
    let me = std::process::id() as i32;
    let windows = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    let (layer_key, pid_key, name_key) = (
        CFString::new("kCGWindowLayer"),
        CFString::new("kCGWindowOwnerPID"),
        CFString::new("kCGWindowOwnerName"),
    );
    for item in windows.iter() {
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(*item as CFDictionaryRef) };
        let number = |k: &CFString| {
            dict.find(k)
                .and_then(|v| v.downcast::<CFNumber>())
                .and_then(|n| n.to_i64())
        };
        let (Some(0), Some(pid)) = (number(&layer_key), number(&pid_key)) else {
            continue;
        };
        if pid as i32 == me {
            continue;
        }
        let name = dict
            .find(&name_key)
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
            .unwrap_or_default();
        return Some((pid as i32, name));
    }
    None
}

pub fn app_name(pid: i32) -> Option<String> {
    AxElement::application(pid)?
        .attr("AXTitle")
        .as_ref()
        .and_then(as_string)
}

/// Bring an app to the front so keystrokes reach it.
pub fn activate(pid: i32) -> bool {
    AxElement::application(pid).is_some_and(|app| app.set_bool("AXFrontmost", true))
}
