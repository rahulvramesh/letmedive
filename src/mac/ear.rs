//! The microphone, through `native/ear.swift`: Apple's on-device speech
//! recognizer streams words while you talk. Without it, the Swift side hands
//! over each spoken phrase as WAV for the cloud transcriber in
//! [`crate::agent::stt`].

use std::ffi::{CStr, CString, c_char};
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum EarEvent {
    /// Listening started with this recognizer: `apple-speech`,
    /// `apple-dictation`, or `cloud`.
    Engine {
        name: String,
    },
    Note {
        msg: String,
    },
    /// Microphone loudness, 0 to 1, about 20 times a second.
    Level {
        v: f32,
    },
    /// The fallback heard someone start talking.
    Speech,
    /// Words of the phrase in progress; each replaces the last.
    Partial {
        text: String,
    },
    /// A finished phrase.
    Final {
        text: String,
    },
    /// A phrase as base64 16 kHz WAV, for the cloud transcriber. `partial`
    /// marks the audio so far at a pause inside phrase number `phrase`; `k`
    /// orders those snapshots. The finished phrase comes last.
    Utterance {
        wav: String,
        #[serde(default)]
        phrase: u64,
        #[serde(default)]
        partial: bool,
        #[serde(default)]
        k: u32,
    },
    Error {
        msg: String,
    },
    Stopped,
}

unsafe extern "C" {
    fn ear_start(options: *const c_char, callback: extern "C" fn(*const c_char));
    fn ear_stop();
}

static SINK: Mutex<Option<async_channel::Sender<EarEvent>>> = Mutex::new(None);

extern "C" fn on_event(line: *const c_char) {
    if line.is_null() {
        return;
    }
    let line = unsafe { CStr::from_ptr(line) }.to_string_lossy();
    match serde_json::from_str::<EarEvent>(&line) {
        Ok(event) => {
            if let Some(tx) = SINK.lock().unwrap().as_ref() {
                let _ = tx.try_send(event);
            }
        }
        Err(e) => log::warn!("ear: {e}: {line}"),
    }
}

/// Starts listening and sends every event to `events`. `LETMEDIVE_STT` picks
/// the recognizer (`auto`, `apple`, or `cloud`) and `LETMEDIVE_LOCALE` the
/// language; both default to Apple's recognizer in the Mac's language.
pub fn start(events: async_channel::Sender<EarEvent>) {
    *SINK.lock().unwrap() = Some(events);
    let options = json!({
        "engine": std::env::var("LETMEDIVE_STT").ok(),
        "locale": std::env::var("LETMEDIVE_LOCALE").ok(),
    })
    .to_string();
    let options = CString::new(options).unwrap();
    unsafe { ear_start(options.as_ptr(), on_event) };
}

pub fn stop() {
    unsafe { ear_stop() };
}
