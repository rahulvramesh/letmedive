//! What the person has told Letmedive to remember: standing instructions
//! ("use Apple Mail for email"), how fast it moves, and the colors of its
//! messages. Stored next to the model settings in
//! `~/.config/letmedive/config.json`; the person can edit that file or just
//! ask, and the model saves the change with the `update_settings` tool.

use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Deliberate,
    #[default]
    Balanced,
    Fast,
}

impl Speed {
    pub fn parse(s: &str) -> Option<Speed> {
        match s.trim().to_lowercase().as_str() {
            "deliberate" | "slow" | "slower" => Some(Speed::Deliberate),
            "balanced" | "normal" | "default" => Some(Speed::Balanced),
            "fast" | "faster" | "quick" => Some(Speed::Fast),
            _ => None,
        }
    }

    /// Multiplies how long the cursor takes to glide to a target.
    pub fn glide_factor(self) -> f64 {
        match self {
            Speed::Deliberate => 2.2,
            Speed::Balanced => 1.0,
            Speed::Fast => 0.45,
        }
    }

    /// Seconds the person gets to cancel before something is sent or deleted.
    pub fn review_seconds(self) -> f64 {
        match self {
            Speed::Deliberate => 6.0,
            Speed::Balanced => 4.0,
            Speed::Fast => 3.0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Standing instructions, added to every task.
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub action_speed: Speed,
    /// Message bubble background and text colors, such as "#1e3a8a" or
    /// "yellow". Empty picks dark or light to fit the screen.
    #[serde(default)]
    pub reply_background: String,
    #[serde(default)]
    pub reply_text: String,
}

const KEYS: [&str; 4] = [
    "instructions",
    "action_speed",
    "reply_background",
    "reply_text",
];

fn path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/.config/letmedive/config.json")
}

fn read_file() -> Value {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}))
}

/// The worker reads the speed for every move, so a change applies at once.
static SPEED: AtomicU8 = AtomicU8::new(1);

pub fn speed() -> Speed {
    match SPEED.load(Ordering::Relaxed) {
        0 => Speed::Deliberate,
        2 => Speed::Fast,
        _ => Speed::Balanced,
    }
}

fn set_speed(speed: Speed) {
    SPEED.store(speed as u8, Ordering::Relaxed);
}

pub fn load() -> Settings {
    let file = read_file();
    let mut picked = serde_json::Map::new();
    for key in KEYS {
        if let Some(v) = file.get(key) {
            picked.insert(key.into(), v.clone());
        }
    }
    let settings: Settings = serde_json::from_value(Value::Object(picked)).unwrap_or_else(|e| {
        log::warn!("ignoring bad settings in {}: {e}", path());
        Settings::default()
    });
    set_speed(settings.action_speed);
    settings
}

/// Writes the settings into config.json, keeping the file's other keys.
pub fn save(settings: &Settings) -> Result<()> {
    let mut file = read_file();
    let Value::Object(map) = &mut file else {
        anyhow::bail!("{} is not a JSON object", path());
    };
    let Value::Object(new) = serde_json::to_value(settings)? else {
        unreachable!()
    };
    map.extend(new);
    let path = path();
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&file)? + "\n")
        .with_context(|| format!("writing {path}"))?;
    set_speed(settings.action_speed);
    Ok(())
}

impl Settings {
    /// The part of the system prompt that carries the settings.
    pub fn prompt(&self) -> String {
        let mut s = format!(
            "\n\nCurrent settings (change them with update_settings): action speed {:?}; message colors {}.",
            self.action_speed,
            if self.reply_background.is_empty() && self.reply_text.is_empty() {
                "automatic".to_string()
            } else {
                format!(
                    "background {} text {}",
                    or_auto(&self.reply_background),
                    or_auto(&self.reply_text)
                )
            }
        );
        if !self.instructions.trim().is_empty() {
            s.push_str(&format!(
                "\nThe person's standing instructions, which always apply:\n{}",
                self.instructions.trim()
            ));
        }
        s
    }
}

fn or_auto(s: &str) -> &str {
    if s.is_empty() { "automatic" } else { s }
}
