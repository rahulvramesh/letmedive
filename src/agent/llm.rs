//! Streaming client for any OpenAI-compatible `/chat/completions` endpoint
//! (OrcaRouter, DeepSeek, OpenAI, ...).
//!
//! The key trick for speed: a tool call is handed to the caller the moment its
//! JSON arguments are complete, while the model is still streaming the next
//! one. The executor can already be clicking while the model is "talking".

use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// Extra top-level request fields, merged into every request body
    /// (for example `{"reasoning_effort": "low"}`).
    #[serde(default)]
    pub extra_body: Value,
    /// Transcribes speech when the Mac can't do it on device.
    pub stt_model: String,
    /// Names the conversation for routing and prompt caching; OpenCode Go
    /// rejects chat requests without it.
    #[serde(skip)]
    pub session: String,
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

pub enum StreamEvent {
    Text(String),
    ToolCall(ToolCall),
}

#[derive(Default, Debug)]
pub struct Completion {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub ttft_ms: Option<u128>,
    pub total_ms: u128,
    pub usage: Option<Value>,
}

impl Completion {
    /// The assistant message to append to the conversation history.
    pub fn to_message(&self) -> Value {
        let mut msg = json!({ "role": "assistant", "content": self.text });
        if !self.reasoning.is_empty() {
            // DeepSeek thinking mode expects its reasoning back within a tool-use turn.
            msg["reasoning_content"] = json!(self.reasoning);
        }
        if !self.tool_calls.is_empty() {
            msg["tool_calls"] = self
                .tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.name, "arguments": c.arguments },
                    })
                })
                .collect();
        }
        msg
    }
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
    emitted: bool,
}

impl PartialCall {
    fn ready(&self) -> bool {
        !self.emitted
            && !self.name.is_empty()
            && self.arguments.trim_end().ends_with('}')
            && serde_json::from_str::<Value>(&self.arguments).is_ok()
    }

    fn take(&mut self, index: usize) -> ToolCall {
        self.emitted = true;
        ToolCall {
            id: if self.id.is_empty() {
                format!("call_{index}")
            } else {
                self.id.clone()
            },
            name: self.name.clone(),
            arguments: if self.arguments.trim().is_empty() {
                "{}".into()
            } else {
                self.arguments.clone()
            },
        }
    }
}

pub async fn stream_chat(
    http: &reqwest::Client,
    cfg: &LlmConfig,
    messages: &[Value],
    tools: &Value,
    mut on_event: impl FnMut(StreamEvent),
) -> Result<Completion> {
    let started = Instant::now();
    let mut body = json!({
        "model": cfg.model,
        "messages": messages,
        "tools": tools,
        "tool_choice": "auto",
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), cfg.extra_body.as_object()) {
        for (k, v) in extra {
            body.insert(k.clone(), v.clone());
        }
    }

    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let response = http
        .post(&url)
        .bearer_auth(&cfg.api_key)
        .header("x-opencode-session", &cfg.session)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        bail!("model API returned {status}: {}", truncate(&text, 600));
    }

    let mut out = Completion::default();
    let mut calls: Vec<PartialCall> = Vec::new();
    let mut buf = String::new();
    let mut stream = response.bytes_stream();

    'outer: while let Some(chunk) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(
            &chunk.context("reading model stream")?,
        ));
        while let Some(nl) = buf.find('\n') {
            let line: String = buf.drain(..=nl).collect();
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break 'outer;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(err) = v.get("error") {
                bail!("model stream error: {err}");
            }
            if let Some(usage) = v.get("usage").filter(|u| !u.is_null()) {
                out.usage = Some(usage.clone());
            }
            let Some(delta) = v.pointer("/choices/0/delta") else {
                continue;
            };
            if out.ttft_ms.is_none() {
                out.ttft_ms = Some(started.elapsed().as_millis());
            }
            if let Some(r) = delta.get("reasoning_content").and_then(Value::as_str) {
                out.reasoning.push_str(r);
            }
            if let Some(t) = delta.get("content").and_then(Value::as_str) {
                out.text.push_str(t);
                on_event(StreamEvent::Text(t.to_string()));
            }
            for tc in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let index = tc
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(calls.len() as u64) as usize;
                // A new index means every earlier call is finished.
                for (i, earlier) in calls.iter_mut().enumerate().take(index) {
                    if !earlier.emitted && !earlier.name.is_empty() {
                        let call = earlier.take(i);
                        out.tool_calls.push(call.clone());
                        on_event(StreamEvent::ToolCall(call));
                    }
                }
                if calls.len() <= index {
                    calls.resize_with(index + 1, PartialCall::default);
                }
                let call = &mut calls[index];
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    call.id = id.to_string();
                }
                if let Some(name) = tc.pointer("/function/name").and_then(Value::as_str) {
                    call.name.push_str(name);
                }
                if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str) {
                    call.arguments.push_str(args);
                }
                if call.ready() {
                    let call = call.take(index);
                    out.tool_calls.push(call.clone());
                    on_event(StreamEvent::ToolCall(call));
                }
            }
        }
    }

    for (i, call) in calls.iter_mut().enumerate() {
        if !call.emitted && !call.name.is_empty() {
            let call = call.take(i);
            out.tool_calls.push(call.clone());
            on_event(StreamEvent::ToolCall(call));
        }
    }
    out.total_ms = started.elapsed().as_millis();
    Ok(out)
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}
