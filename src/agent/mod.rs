//! The agent: the model client, the tools, the Mac worker that carries out
//! actions, and the session loop that ties them together.

pub mod llm;
pub mod providers;
pub mod session;
pub mod settings;
pub mod stt;
pub mod tools;
pub mod worker;

use std::sync::Arc;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

pub use llm::LlmConfig;

/// Everything the UI shows. Coordinates are global screen points.
#[derive(Clone, Debug)]
pub enum AgentEvent {
    Started {
        task: String,
    },
    Status(String),
    /// Streamed text from the model, shown on screen.
    Say(String),
    Action {
        label: String,
    },
    ActionResult {
        ok: bool,
        text: String,
    },
    Cursor {
        x: f64,
        y: f64,
        ms: u64,
    },
    Click {
        x: f64,
        y: f64,
    },
    Point {
        x: f64,
        y: f64,
        label: String,
    },
    /// A message bubble centered at (x, y). `light` means the screen there is
    /// bright, so the bubble should be dark. Colors, when set, win over that.
    Bubble {
        x: f64,
        y: f64,
        text: String,
        light: bool,
        background: Option<String>,
        text_color: Option<String>,
    },
    /// A drawing that stays on screen until cleared. The shape's coordinates
    /// are global screen points; a circle's size is its radius in points.
    Draw {
        id: usize,
        shape: tools::Shape,
        color: Option<String>,
        text: String,
    },
    /// Remove these drawings, or every drawing and highlight if empty.
    Clear {
        ids: Vec<usize>,
    },
    /// Something will be sent or deleted in `seconds` unless the person
    /// cancels.
    Review {
        action: String,
        seconds: f64,
    },
    ReviewDone,
    /// The person is using the mouse or keyboard, so the agent waits.
    Paused(bool),
    Timing {
        step: usize,
        observe_ms: u128,
        ttft_ms: Option<u128>,
        model_ms: u128,
        act_ms: u128,
    },
    Finished {
        ok: bool,
        summary: String,
    },
}

/// Messages to a running session.
pub enum Control {
    /// A note for the model from the person: more they typed or said.
    Steer(String),
    Stop(String),
}

/// Messages from the UI.
pub enum Command {
    Submit {
        text: String,
        hint_pid: Option<i32>,
    },
    /// Spoken words: what phrase number `phrase` has said so far, or all of
    /// it once `finished`. The first words start a task before the person
    /// finishes talking; the rest update it.
    Speech {
        text: String,
        phrase: u64,
        finished: bool,
        hint_pid: Option<i32>,
    },
    Stop,
    /// Cancel what a review is waiting on, which ends the task.
    Cancel,
    /// Skip the rest of a review's countdown.
    Approve,
}

/// What to tell the model about spoken words: as a note to a running task,
/// and as a new task. `continues` means earlier words of the same phrase
/// already reached the agent.
fn speech_notes(text: &str, finished: bool, continues: bool) -> (String, String) {
    const WAIT: &str = "Start on what is already clear, but don't type, send, or choose anything their next words could change.";
    match (finished, continues) {
        (false, _) => (
            format!("The person is still talking. So far they have said: \"{text}\". {WAIT}"),
            format!(
                "{text}\n\n(The person is still talking; this is only the start of their request. {WAIT} When nothing more is clear yet, call done; the rest arrives as a new request.)"
            ),
        ),
        (true, true) => (
            format!("The person finished talking. Their whole request: \"{text}\""),
            format!(
                "{text}\n\n(You already began on this while they were talking. Carry on from what is on screen; don't redo what is done.)"
            ),
        ),
        (true, false) => (format!("The person adds: {text}"), text.to_string()),
    }
}

/// How long a drawing takes to draw itself, while the cursor traces it.
pub const DRAW_MS: u64 = 450;

pub const DEFAULT_BASE_URL: &str = "https://api.orcarouter.ai/v1";
pub const DEFAULT_MODEL: &str = "deepseek/deepseek-v4.1-flash-1214";
/// Used only when on-device speech recognition isn't available.
pub const DEFAULT_STT_MODEL: &str = "openai/gpt-audio-1.5";

/// Reads the model settings. Environment variables win; apps opened from
/// Finder get no shell environment, so `~/.config/letmedive/config.json`
/// (`base_url`, `api_key`, `model`) and `~/.config/letmedive/api_key` work too.
pub fn load_config() -> Result<LlmConfig> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let dir = std::env::var("HOME")
        .map(|h| format!("{h}/.config/letmedive"))
        .unwrap_or_default();
    let file: Value = match std::fs::read_to_string(format!("{dir}/config.json")) {
        Ok(raw) => serde_json::from_str(&raw)
            .with_context(|| format!("{dir}/config.json is not valid JSON"))?,
        Err(_) => json!({}),
    };
    let from_file = |k: &str| {
        file.get(k)
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
            .map(str::to_string)
    };
    let api_key = env("LETMEDIVE_API_KEY")
        .or_else(|| env("ORCAROUTER_API_KEY"))
        .or_else(|| from_file("api_key"))
        .or_else(|| {
            std::fs::read_to_string(format!("{dir}/api_key"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        // A model running on this Mac, such as through Ollama, needs no key.
        .or_else(|| {
            let local = ["http://localhost", "http://127.0.0.1"];
            let base = from_file("base_url").unwrap_or_default();
            local.iter().any(|l| base.starts_with(l)).then(String::new)
        })
        .with_context(|| format!("No API key. Add one in Settings, or put it in {dir}/api_key"))?;
    let extra_body: Value = match env("LETMEDIVE_EXTRA_BODY") {
        Some(raw) => serde_json::from_str(&raw).context("LETMEDIVE_EXTRA_BODY is not JSON")?,
        // Thinking off: faster, and the model then answers on the 0-1000 grid.
        None => file
            .get("extra_body")
            .cloned()
            .unwrap_or_else(|| json!({ "thinking": { "type": "disabled" } })),
    };
    Ok(LlmConfig {
        base_url: env("LETMEDIVE_BASE_URL")
            .or_else(|| from_file("base_url"))
            .unwrap_or_else(|| DEFAULT_BASE_URL.into()),
        api_key,
        model: env("LETMEDIVE_MODEL")
            .or_else(|| from_file("model"))
            .unwrap_or_else(|| DEFAULT_MODEL.into()),
        extra_body,
        stt_model: env("LETMEDIVE_STT_MODEL")
            .or_else(|| from_file("stt_model"))
            .unwrap_or_else(|| DEFAULT_STT_MODEL.into()),
        session: String::new(),
    })
}

/// Runs sessions one at a time. Text submitted while a session runs steers it;
/// pressing Esc twice stops it. (Moving the mouse only pauses it; see
/// `mac::watch`.)
pub fn spawn_controller(
    rt: &tokio::runtime::Handle,
    events: async_channel::Sender<AgentEvent>,
    takeover: bool,
) -> UnboundedSender<Command> {
    let (tx, mut rx) = unbounded_channel::<Command>();
    let worker = Arc::new(worker::Worker::spawn(events.clone()));
    let (sig_tx, mut sig_rx) = unbounded_channel();
    if takeover {
        crate::mac::watch::start(sig_tx.clone());
    }
    rt.spawn(async move {
        let _keep_open = sig_tx;
        let mut active: Option<(UnboundedSender<Control>, tokio::task::JoinHandle<()>)> = None;
        // The phrase whose first words started or updated the current task
        // while the person was still saying it.
        let mut early: Option<u64> = None;
        let memory = Arc::new(std::sync::Mutex::new(session::Memory::default()));
        let start = |task: String, hint_pid| {
            let (ctl_tx, ctl_rx) = unbounded_channel();
            let handle = tokio::spawn(session::run(task, worker.clone(), events.clone(), ctl_rx, hint_pid, memory.clone()));
            (ctl_tx, handle)
        };
        // Checked when each message arrives: a session can end while we wait.
        let running = |active: &Option<(UnboundedSender<Control>, tokio::task::JoinHandle<()>)>| {
            active.as_ref().filter(|(_, h)| !h.is_finished()).map(|(c, _)| c.clone())
        };
        loop {
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    None => break,
                    Some(Command::Submit { text, hint_pid }) => {
                        early = None;
                        match running(&active) {
                            Some(ctl) => { let _ = ctl.send(Control::Steer(format!("The person adds: {text}"))); }
                            None => active = Some(start(text, hint_pid)),
                        }
                    }
                    Some(Command::Speech { text, phrase, finished, hint_pid }) => {
                        let (steer, task) = speech_notes(&text, finished, early == Some(phrase));
                        match running(&active) {
                            Some(ctl) => { let _ = ctl.send(Control::Steer(steer)); }
                            None => active = Some(start(task, hint_pid)),
                        }
                        early = (!finished).then_some(phrase);
                    }
                    Some(cmd @ (Command::Stop | Command::Cancel)) => if let Some(ctl) = running(&active) {
                        worker.stop();
                        let why = if matches!(cmd, Command::Cancel) { "you cancelled it" } else { "you stopped it" };
                        let _ = ctl.send(Control::Stop(why.into()));
                    },
                    Some(Command::Approve) => worker.approve(),
                },
                Some(signal) = sig_rx.recv() => if let Some(ctl) = running(&active) {
                    worker.stop();
                    let crate::mac::watch::UserSignal::EscapeTwice = signal;
                    let _ = ctl.send(Control::Stop("you pressed Esc twice".into()));
                },
            }
        }
    });
    tx
}
