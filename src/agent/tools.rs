//! The tools the model can call, and parsing its calls into [`Action`]s.
//!
//! Pointer coordinates are on a 0–1000 grid over the screenshot on both axes;
//! docs/MODEL_NOTES.md explains why. Elements are referred to by the ids in the
//! latest observation.

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Element(usize),
    Grid(f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Click {
        target: Target,
        button: String,
        count: u32,
    },
    Type {
        text: String,
        element: Option<usize>,
        submit: bool,
    },
    Key(String),
    Scroll {
        direction: Direction,
        amount: f64,
        target: Option<Target>,
    },
    Drag {
        from: (f64, f64),
        to: (f64, f64),
    },
    OpenApp {
        app: String,
        url: Option<String>,
    },
    Wait(f64),
    Point {
        x: f64,
        y: f64,
        label: String,
    },
    Say {
        text: String,
        at: Option<(f64, f64)>,
        background: Option<String>,
        text_color: Option<String>,
    },
    Draw {
        shape: Shape,
        color: Option<String>,
        /// A label next to the shape, or a note's text.
        text: String,
    },
    /// Remove these drawings, or all of them (and point highlights) if empty.
    ClearDrawings(Vec<usize>),
    /// Show what is about to be sent or deleted, and give the person a few
    /// seconds to cancel.
    Review(String),
    UpdateSettings(SettingsChange),
    Done(String),
}

/// Grid points, like every other coordinate the model sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Circle {
        at: (f64, f64),
        size: f64,
    },
    Box {
        from: (f64, f64),
        to: (f64, f64),
    },
    /// Points at `to` from `from`.
    Arrow {
        from: (f64, f64),
        to: (f64, f64),
    },
    Underline {
        from: (f64, f64),
        to: (f64, f64),
    },
    Note {
        at: (f64, f64),
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsChange {
    pub instructions: Option<String>,
    pub action_speed: Option<String>,
    pub reply_background: Option<String>,
    pub reply_text: Option<String>,
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": { "type": "object", "properties": properties, "required": required },
        }
    })
}

pub fn schema() -> Value {
    let grid = "on the 0-1000 screen grid: 0 is the left/top edge of the screenshot, 1000 the right/bottom edge";
    let element =
        json!({ "type": "integer", "description": "Element id from the latest observation." });
    let x = json!({ "type": "number", "description": format!("X {grid}.") });
    let y = json!({ "type": "number", "description": format!("Y {grid}.") });
    json!([
        tool(
            "click",
            "Click something on screen. Prefer `element` (an id from the latest observation); use x and y only for things missing from the element list.",
            json!({
                "element": element, "x": x, "y": y,
                "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "Defaults to left." },
                "count": { "type": "integer", "description": "2 for a double-click. Defaults to 1." },
            }),
            &[],
        ),
        tool(
            "type_text",
            "Type literal text with the keyboard. Give `element` to click that field first. Set `submit` to press Return afterwards.",
            json!({
                "text": { "type": "string" },
                "element": element,
                "submit": { "type": "boolean", "description": "Press Return after typing." },
            }),
            &["text"],
        ),
        tool(
            "press_key",
            "Press a key or key combination in xdotool syntax, e.g. \"Return\", \"Tab\", \"Escape\", \"Down\", \"super+l\", \"super+t\", \"ctrl+shift+Tab\". super is the Command key.",
            json!({ "key": { "type": "string" } }),
            &["key"],
        ),
        tool(
            "scroll",
            "Scroll the content under an element or point (defaults to the front window).",
            json!({
                "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                "amount": { "type": "number", "description": "How far, in screen heights. Defaults to 0.6." },
                "element": element, "x": x, "y": y,
            }),
            &["direction"],
        ),
        tool(
            "drag",
            "Drag with the left mouse button from one grid point to another.",
            json!({
                "from_x": { "type": "number" }, "from_y": { "type": "number" },
                "to_x": { "type": "number" }, "to_y": { "type": "number" },
            }),
            &["from_x", "from_y", "to_x", "to_y"],
        ),
        tool(
            "open_app",
            "Launch or switch to a Mac app by name, such as \"Safari\", \"Google Chrome\", \"Notes\" or \"System Settings\". Optionally open a URL or file in it.",
            json!({
                "app": { "type": "string" },
                "url": { "type": "string", "description": "Optional URL or file path to open in the app." },
            }),
            &["app"],
        ),
        tool(
            "wait",
            "Wait for something slow, such as a page load, before looking again.",
            json!({ "seconds": { "type": "number", "description": "At most 5." } }),
            &["seconds"],
        ),
        tool(
            "point",
            "Highlight a spot on the person's screen with a short label, without clicking. Use it to show or teach where something is.",
            json!({ "x": x, "y": y, "label": { "type": "string" } }),
            &["x", "y", "label"],
        ),
        tool(
            "say",
            "Write a short message to the person in a large bubble on their screen: a greeting, an answer, or something they should notice. Give x and y for the bubble's center: an empty, calm area near what the message is about, never over text they are reading or what you are working on.",
            json!({
                "text": { "type": "string", "description": "At most one short sentence." },
                "x": x, "y": y,
                "background": { "type": "string", "description": "Optional bubble color for this message, as a CSS color name or #rrggbb. Omit to use the saved setting." },
                "text_color": { "type": "string", "description": "Optional text color, as a CSS color name or #rrggbb." },
            }),
            &["text"],
        ),
        tool(
            "draw",
            "Draw on the person's screen to show or teach something, like a teacher with a marker. It stays until cleared. circle: around (x, y), `size` is the radius in grid units. arrow: from (x, y) to its tip at (to_x, to_y); give only x and y to point at (x, y) from below right. box: from corner (x, y) to corner (to_x, to_y). underline: from (x, y) to (to_x, y). note: a sticky note centered at (x, y) holding `text`. Returns the drawing's id.",
            json!({
                "shape": { "type": "string", "enum": ["circle", "arrow", "box", "underline", "note"] },
                "x": x, "y": y,
                "to_x": { "type": "number" }, "to_y": { "type": "number" },
                "size": { "type": "number", "description": "Circle radius in grid units. Defaults to 30." },
                "text": { "type": "string", "description": "A note's text, or a short label shown beside the shape." },
                "color": { "type": "string", "description": "CSS color name or #rrggbb. Defaults to red." },
            }),
            &["shape", "x", "y"],
        ),
        tool(
            "clear_drawings",
            "Remove drawings and highlights from the person's screen. Give `ids` to remove only those; omit it to clear everything.",
            json!({ "ids": { "type": "array", "items": { "type": "integer" } } }),
            &[],
        ),
        tool(
            "review",
            "Call right before an action that sends, posts, buys, pays, or permanently deletes something, in the same turn as that action. It shows the person what is about to happen and gives them a few seconds to cancel; if they don't, it returns and you go ahead.",
            json!({ "action": { "type": "string", "description": "What is about to happen, such as \"Send the email to Alex\"." } }),
            &["action"],
        ),
        tool(
            "update_settings",
            "Save a lasting preference the person states: standing instructions (\"always use Apple Mail\"), how fast you move, or the colors of your messages. Only include what changes.",
            json!({
                "instructions": { "type": "string", "description": "The complete new standing instructions, one short instruction per line, replacing the current ones; keep the ones that still apply." },
                "action_speed": { "type": "string", "enum": ["deliberate", "balanced", "fast"] },
                "reply_background": { "type": "string", "description": "Message bubble color, CSS name or #rrggbb; empty string for automatic." },
                "reply_text": { "type": "string", "description": "Message text color, CSS name or #rrggbb; empty string for automatic." },
            }),
            &[],
        ),
        tool(
            "done",
            "Finish. Call it when the task is complete, cannot be done, or needs the person to confirm something. `summary` is one short sentence shown to them; if they asked a question, it is the answer.",
            json!({ "summary": { "type": "string" } }),
            &["summary"],
        ),
    ])
}

/// A number, also accepting numeric strings (some models quote ids).
fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .ok(),
        _ => None,
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn element(v: &Value) -> Option<usize> {
    ["element", "element_index", "id"]
        .iter()
        .find_map(|k| num(v, k))
        .filter(|n| *n >= 0.0)
        .map(|n| n as usize)
}

fn target(v: &Value) -> Option<Target> {
    element(v)
        .map(Target::Element)
        .or_else(|| Some(Target::Grid(num(v, "x")?, num(v, "y")?)))
}

pub fn parse(name: &str, arguments: &str) -> Result<Action> {
    let v: Value = if arguments.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(arguments)
            .with_context(|| format!("arguments are not valid JSON: {arguments}"))?
    };
    Ok(match name {
        "click" => Action::Click {
            target: target(&v).context("click needs `element`, or `x` and `y`")?,
            button: text(&v, "button").unwrap_or_else(|| "left".into()),
            count: num(&v, "count").unwrap_or(1.0).clamp(1.0, 3.0) as u32,
        },
        "type_text" => Action::Type {
            text: text(&v, "text").context("type_text needs `text`")?,
            element: element(&v),
            submit: v.get("submit").and_then(Value::as_bool).unwrap_or(false),
        },
        "press_key" => Action::Key(text(&v, "key").context("press_key needs `key`")?),
        "scroll" => Action::Scroll {
            direction: match text(&v, "direction")
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("up") => Direction::Up,
                Some("down") => Direction::Down,
                Some("left") => Direction::Left,
                Some("right") => Direction::Right,
                other => bail!("scroll direction must be up, down, left or right, not {other:?}"),
            },
            amount: num(&v, "amount").unwrap_or(0.6),
            target: target(&v),
        },
        "drag" => Action::Drag {
            from: (
                num(&v, "from_x").context("from_x")?,
                num(&v, "from_y").context("from_y")?,
            ),
            to: (
                num(&v, "to_x").context("to_x")?,
                num(&v, "to_y").context("to_y")?,
            ),
        },
        "open_app" => Action::OpenApp {
            app: text(&v, "app").context("open_app needs `app`")?,
            url: text(&v, "url").filter(|u| !u.trim().is_empty()),
        },
        "wait" => Action::Wait(num(&v, "seconds").unwrap_or(1.0)),
        "point" => Action::Point {
            x: num(&v, "x").context("point needs `x`")?,
            y: num(&v, "y").context("point needs `y`")?,
            label: text(&v, "label").unwrap_or_default(),
        },
        "say" => Action::Say {
            text: text(&v, "text").context("say needs `text`")?,
            at: num(&v, "x").zip(num(&v, "y")),
            background: text(&v, "background").filter(|s| !s.trim().is_empty()),
            text_color: text(&v, "text_color").filter(|s| !s.trim().is_empty()),
        },
        "draw" => {
            let at = (
                num(&v, "x").context("draw needs `x`")?,
                num(&v, "y").context("draw needs `y`")?,
            );
            let to = num(&v, "to_x").zip(num(&v, "to_y"));
            let shape = match text(&v, "shape")
                .unwrap_or_default()
                .to_lowercase()
                .as_str()
            {
                "circle" => Shape::Circle {
                    at,
                    size: num(&v, "size").unwrap_or(30.0).clamp(8.0, 300.0),
                },
                // Like box and underline: from (x, y) to (to_x, to_y). With
                // no `to`, (x, y) is what it points at.
                "arrow" => match to {
                    Some(to) => Shape::Arrow { from: at, to },
                    None => Shape::Arrow {
                        from: ((at.0 + 70.0).min(1000.0), (at.1 + 70.0).min(1000.0)),
                        to: at,
                    },
                },
                "box" => Shape::Box {
                    from: at,
                    to: to.context("a box needs `to_x` and `to_y`")?,
                },
                "underline" => Shape::Underline {
                    from: at,
                    to: (num(&v, "to_x").context("an underline needs `to_x`")?, at.1),
                },
                "note" => Shape::Note { at },
                other => {
                    bail!("shape must be circle, arrow, box, underline or note, not {other:?}")
                }
            };
            Action::Draw {
                shape,
                color: text(&v, "color").filter(|s| !s.trim().is_empty()),
                text: text(&v, "text").unwrap_or_default(),
            }
        }
        "clear_drawings" => Action::ClearDrawings(
            v.get("ids")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|i| i.as_u64().or_else(|| i.as_str()?.trim().parse().ok()))
                        .map(|i| i as usize)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "review" => Action::Review(text(&v, "action").context("review needs `action`")?),
        "update_settings" => Action::UpdateSettings(SettingsChange {
            instructions: text(&v, "instructions"),
            action_speed: text(&v, "action_speed"),
            reply_background: text(&v, "reply_background"),
            reply_text: text(&v, "reply_text"),
        }),
        "done" => Action::Done(text(&v, "summary").unwrap_or_else(|| "Done.".into())),
        other => bail!("unknown tool `{other}`"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_ids_win_over_coordinates_and_accept_strings() {
        let a = parse("click", r#"{"element":"12","x":5,"y":5}"#).unwrap();
        assert_eq!(
            a,
            Action::Click {
                target: Target::Element(12),
                button: "left".into(),
                count: 1
            }
        );
    }

    #[test]
    fn click_falls_back_to_grid_and_needs_a_target() {
        let a = parse("click", r#"{"x":778,"y":494,"count":2}"#).unwrap();
        assert_eq!(
            a,
            Action::Click {
                target: Target::Grid(778.0, 494.0),
                button: "left".into(),
                count: 2
            }
        );
        assert!(parse("click", r#"{"x":778}"#).is_err());
    }

    #[test]
    fn arrow_runs_to_its_tip_or_points_at_x_y_with_a_default_tail() {
        let a = parse(
            "draw",
            r#"{"shape":"arrow","x":880,"y":215,"to_x":923,"to_y":163}"#,
        );
        assert_eq!(
            a.unwrap(),
            Action::Draw {
                shape: Shape::Arrow {
                    from: (880.0, 215.0),
                    to: (923.0, 163.0)
                },
                color: None,
                text: String::new()
            }
        );
        let a = parse("draw", r#"{"shape":"arrow","x":500,"y":960}"#).unwrap();
        assert_eq!(
            a,
            Action::Draw {
                shape: Shape::Arrow {
                    from: (570.0, 1000.0),
                    to: (500.0, 960.0)
                },
                color: None,
                text: String::new()
            }
        );
        assert!(parse("draw", r#"{"shape":"box","x":1,"y":2}"#).is_err());
    }

    #[test]
    fn scroll_without_target_defaults_amount() {
        let a = parse("scroll", r#"{"direction":"Down"}"#).unwrap();
        assert_eq!(
            a,
            Action::Scroll {
                direction: Direction::Down,
                amount: 0.6,
                target: None
            }
        );
    }
}
