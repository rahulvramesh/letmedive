//! One task from start to finish: look, ask the model, act, repeat.
//!
//! Each step streams the model's reply and hands every tool call to the worker
//! the moment its arguments are complete, so the first click often lands
//! before the model has finished writing the rest of its plan.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

use super::llm::{self, StreamEvent, ToolCall};
use super::tools::{self, Action};
use super::worker::Worker;
use super::{AgentEvent, Control};

const MAX_STEPS: usize = 40;
/// Observations older than this many steps shrink to their first two lines.
const KEEP_FULL_OBSERVATIONS: usize = 3;

const SYSTEM_PROMPT: &str = "You are Letmedive. You operate the person's Mac while they watch, turning what they ask for into actions, fast and accurately.

Every turn you get a screenshot of the main display and an observation: the frontmost app and window, a numbered list of interactive elements with their centers, and visible text.

Coordinates: every x and y you send or read is on a 0-1000 grid over the screenshot on both axes. (0,0) is the top-left corner and (1000,1000) the bottom-right. Never use pixels.

How to work:
- Click elements by id from the latest observation. Use x and y only for things missing from the list. Ids change every turn.
- Batch every action whose target is already visible, in one turn: all the calculator keys for 12×7, or a click on a search field followed by type_text with submit. Look again only when the screen will change in a way you can't predict.
- Use open_app to start or switch apps. To search the web, open the browser, press super+l, and type the query with submit set to true, so the person sees the search happen.
- Keyboard shortcuts are often fastest; super is the Command key.
- Don't ask the person questions; make a sensible choice.
- Do what they asked and stop there: don't save, close, or send anything they didn't ask for.
- Before anything that sends, posts, buys, pays, or permanently deletes, call review with what is about to happen, then the action itself, in the same turn. The person gets a few seconds to cancel. Moving things to the Trash needs no review.
- Keep any text you write to one short sentence; it is shown on screen.
- To talk to the person (they ask you to say something, greet them, write or show something on their screen, or ask a question you can answer), use say to write it on their screen, then call done. Type into an app only when they name the app, person, or field to send it to; an open chat doesn't make 'say hello' a message to someone else.
- When they ask where something is or how to do it themselves, show them instead of doing it: draw a circle or arrow on it (add a short text label), or put a note beside it, then call done. Drawings stay until cleared; when they ask you to clear or remove them, call clear_drawings.
- When they state a lasting preference (always use a certain app, move slower or faster, show your messages in other colors), call update_settings, confirm with say, then call done unless they also asked for a task. A one-off color for a single message goes in say itself.
- If the person moves the mouse or types, you pause automatically; when told your actions were skipped, look at the new screen and carry on from there.
- When the task is done, call done with a one-sentence summary. If the person only asked a question, answer it in done.";

enum Pending {
    Waiting(oneshot::Receiver<Result<String, String>>),
    Ready(Result<String, String>),
}

pub async fn run(
    task: String,
    worker: Arc<Worker>,
    events: async_channel::Sender<AgentEvent>,
    mut ctl: UnboundedReceiver<Control>,
    hint_pid: Option<i32>,
) {
    let _ = events.try_send(AgentEvent::Started { task: task.clone() });
    let result = drive(&task, &worker, &events, &mut ctl, hint_pid).await;
    worker.end();
    let (ok, summary) = match result {
        Ok(summary) => (true, summary),
        Err(e) => (false, format!("{e:#}")),
    };
    let _ = events.try_send(AgentEvent::Finished { ok, summary });
}

async fn drive(
    task: &str,
    worker: &Arc<Worker>,
    events: &async_channel::Sender<AgentEvent>,
    ctl: &mut UnboundedReceiver<Control>,
    hint_pid: Option<i32>,
) -> Result<String> {
    let emit = |e: AgentEvent| {
        let _ = events.try_send(e);
    };
    let cfg = super::load_config()?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    worker.reset_stop();
    emit(AgentEvent::Status("Starting".into()));
    worker.begin(hint_pid).await?;

    let tool_schema = tools::schema();
    let system = format!("{SYSTEM_PROMPT}{}", super::settings::load().prompt());
    let mut messages = vec![
        json!({ "role": "system", "content": system }),
        json!({ "role": "user", "content": format!("Task: {task}") }),
    ];
    let mut observations: Vec<usize> = Vec::new();
    let mut steering: Vec<String> = Vec::new();

    for step in 1..=MAX_STEPS {
        while let Ok(c) = ctl.try_recv() {
            match c {
                Control::Steer(t) => steering.push(t),
                Control::Stop(why) => bail!("Stopped: {why}."),
            }
        }
        for t in steering.drain(..) {
            messages.push(json!({ "role": "user", "content": t }));
        }

        emit(AgentEvent::Status("Looking".into()));
        let t_observe = Instant::now();
        let obs = worker.observe().await?;
        let observe_ms = t_observe.elapsed().as_millis();
        log::info!(
            "step {step}: {} · {} elements · settle {}ms · ax {}ms",
            obs.app,
            obs.elements,
            obs.settle_ms,
            obs.ax_ms
        );
        shrink_old_observations(&mut messages, &observations);
        let mut content = vec![json!({ "type": "text", "text": obs.text })];
        if let Some(jpeg) = &obs.jpeg {
            let url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(jpeg)
            );
            content.push(json!({ "type": "image_url", "image_url": { "url": url } }));
        }
        observations.push(messages.len());
        messages.push(json!({ "role": "user", "content": content }));

        emit(AgentEvent::Status("Thinking".into()));
        let mut pending: Vec<(ToolCall, Pending)> = Vec::new();
        let mut done: Option<String> = None;
        let mut first_action: Option<Instant> = None;
        let t_model = Instant::now();
        let completion = {
            let on_event = |event: StreamEvent| match event {
                StreamEvent::Text(t) => emit(AgentEvent::Say(t)),
                StreamEvent::ToolCall(call) => {
                    log::info!("  tool {} {}", call.name, call.arguments);
                    let p = match tools::parse(&call.name, &call.arguments) {
                        Ok(Action::Done(summary)) => {
                            done = Some(summary);
                            Pending::Ready(Ok("finished".into()))
                        }
                        Ok(action) => {
                            first_action.get_or_insert_with(Instant::now);
                            Pending::Waiting(worker.act(action))
                        }
                        Err(e) => Pending::Ready(Err(format!("{e:#}"))),
                    };
                    pending.push((call, p));
                }
            };
            let stream = llm::stream_chat(&http, &cfg, &messages, &tool_schema, on_event);
            tokio::pin!(stream);
            loop {
                tokio::select! {
                    result = &mut stream => break result,
                    c = ctl.recv() => match c {
                        Some(Control::Steer(t)) => steering.push(t),
                        Some(Control::Stop(why)) => { worker.stop(); bail!("Stopped: {why}."); }
                        None => { worker.stop(); bail!("Stopped."); }
                    },
                }
            }
        }?;
        let model_ms = t_model.elapsed().as_millis();

        messages.push(completion.to_message());
        for (call, p) in pending {
            let result = match p {
                Pending::Ready(r) => r,
                Pending::Waiting(rx) => rx
                    .await
                    .unwrap_or_else(|_| Err("the worker stopped".into())),
            };
            let content = match result {
                Ok(text) => text,
                Err(e) => format!("error: {e}"),
            };
            messages.push(json!({ "role": "tool", "tool_call_id": call.id, "content": content }));
        }
        let act_ms = first_action.map_or(0, |t| t.elapsed().as_millis());
        emit(AgentEvent::Timing {
            step,
            observe_ms,
            ttft_ms: completion.ttft_ms,
            model_ms,
            act_ms,
        });

        let finished = done.or_else(|| {
            let text = completion.text.trim();
            (completion.tool_calls.is_empty() && !text.is_empty()).then(|| text.to_string())
        });
        if let Some(summary) = finished {
            // What the person said or typed during this step still needs an
            // answer, so it isn't finished yet.
            while let Ok(c) = ctl.try_recv() {
                match c {
                    Control::Steer(t) => steering.push(t),
                    Control::Stop(why) => bail!("Stopped: {why}."),
                }
            }
            if steering.is_empty() {
                return Ok(summary);
            }
        } else if completion.tool_calls.is_empty() {
            messages.push(
                json!({ "role": "user", "content": "Continue with a tool call, or call done." }),
            );
        }
    }
    bail!("Stopped after {MAX_STEPS} steps without finishing.")
}

/// Keep only the newest screenshot, and shorten old observations, so long
/// tasks stay fast and inside the context window.
fn shrink_old_observations(messages: &mut [Value], observations: &[usize]) {
    let n = observations.len();
    for (k, &i) in observations.iter().enumerate() {
        let age = n - k;
        let msg = &mut messages[i];
        let text = match &msg["content"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .first()
                .and_then(|p| p["text"].as_str())
                .unwrap_or_default()
                .to_string(),
            _ => continue,
        };
        msg["content"] = if age >= KEEP_FULL_OBSERVATIONS {
            json!(format!(
                "(earlier screen) {}",
                text.lines().take(2).collect::<Vec<_>>().join(" ")
            ))
        } else if text.starts_with("(earlier screen)") || text.ends_with("[screenshot omitted]") {
            json!(text)
        } else {
            json!(format!("{text}[screenshot omitted]"))
        };
    }
}
