# Letmedive

Say or type what you want and Letmedive does it on your Mac while you watch,
in the spirit of OpenAI's Skydive. It sees the screen, reads every app's
accessibility tree, and clicks and types for you with its own cursor. Your
mouse stays yours.

Built in Rust with [GPUI](https://www.gpui.rs) (Zed's GPU UI framework). The
default model is `deepseek/deepseek-v4.1-flash-1214` through OrcaRouter, which
DeepSeek trained for computer use.

## How it works

1. **It listens while you talk.** Like Skydive, the microphone is open from
   the start (⌥D or the mic button mutes it). Audio streams into Apple's
   on-device recognizer (SpeechAnalyzer, macOS 26+), which shows your words
   in the bar as you speak. Each finished phrase starts a task, or steers the
   one already running. If the Mac can't recognize speech on device, Letmedive
   cuts the audio into phrases itself and sends each one to
   `openai/gpt-audio-1.5` for a transcript (about 1.5 s). The Swift side lives
   in `native/ear.swift`; `build.rs` compiles it into the binary.
2. **It sees the screen as a live stream.** ScreenCaptureKit streams the main
   display at up to 15 fps and always holds the newest frame. Grabbing a
   screenshot costs nothing, and frame arrival times show when the screen has
   settled after an action, so no fixed sleeps are needed. Letmedive's own
   windows are left out of the capture.
3. **It reads what's clickable.** The accessibility tree of the frontmost
   window becomes a numbered list (`[12] button "Search" @(778,494)`) in about
   10–100 ms. Chrome and Electron apps get their web accessibility switched on
   first.
4. **The model acts.** Each step sends the screenshot and the element list.
   The reply streams, and each tool call runs the moment its arguments are
   complete, while the rest of the reply is still arriving. Coordinates use a
   0–1000 grid; [docs/MODEL_NOTES.md](docs/MODEL_NOTES.md) shows why pixels
   don't work with this model.
5. **You see everything.** A click-through overlay draws Letmedive's cursor
   (a black dart like Skydive's) gliding along an arc, a scan line when it
   looks, a ripple and spark burst on each click, and labeled highlights
   when it teaches instead of doing. When it has something to tell you, it
   writes it in a large bubble at a spot it picks, dark on bright screens and
   light on dark ones. The bubble closes on your next request, after 12 s, or
   with its ×.
6. **Your input always wins.** Buttons, links, and tabs are pressed through
   accessibility, so your pointer never moves. Other clicks borrow the pointer
   for a few milliseconds and put it back. Moving your mouse or pressing Esc
   twice stops the agent.

## Run it

```sh
mkdir -p ~/.config/letmedive
printf %s "$ORCAROUTER_API_KEY" > ~/.config/letmedive/api_key
scripts/bundle.sh --open
```

`scripts/bundle.sh` builds `dist/Letmedive.app` and signs it, so macOS asks
for Microphone, Screen Recording, and Accessibility on behalf of Letmedive
itself, right at launch. Drag it to Applications if you like, and keep it in
one place: macOS remembers the screen recording approval by the app's
location.

The script signs with a Developer ID certificate if your keychain has one,
and can notarize with `LETMEDIVE_NOTARY_PROFILE`. Otherwise it creates a
"Letmedive Local Signing" certificate once, in its own keychain
(`~/Library/Keychains/letmedive-signing.keychain-db`). Either way, rebuilds
keep the permissions you granted. An ad-hoc signature would lose them on
every build, so the script never uses one. `LETMEDIVE_SIGN_IDENTITY` and
`LETMEDIVE_BUNDLE_ID` override the defaults.

The app writes its log to `~/Library/Logs/Letmedive.log`. `cargo run --release`
still works for development; macOS then asks on behalf of your terminal.
Esc Esc needs Input Monitoring; ⌥Esc works without it.

- **Talk**, or press **⌥Space** to type a request and press Return. Talking
  or typing while it works changes its direction.
- **⌥D** or the mic button mutes or opens the microphone.
- **Esc Esc**, **⌥Esc**, or moving your mouse stops it.
- `letmedive --task "open Safari and search for GPUI"` runs one task in the
  terminal and prints every step with timings.
- `letmedive --probe` prints what the model would see and saves the
  screenshot to `/tmp/letmedive-probe.jpg`.

### Settings

Environment variables take precedence over `~/.config/letmedive/config.json`
(keys `base_url`, `api_key`, `model`, `extra_body`, `stt_model`).

| Variable | Default |
|---|---|
| `LETMEDIVE_BASE_URL` | `https://api.orcarouter.ai/v1` (any OpenAI-compatible API) |
| `LETMEDIVE_API_KEY`, `ORCAROUTER_API_KEY` | also read from `~/.config/letmedive/api_key` |
| `LETMEDIVE_MODEL` | `deepseek/deepseek-v4.1-flash-1214` |
| `LETMEDIVE_EXTRA_BODY` | `{"thinking":{"type":"disabled"}}` |
| `LETMEDIVE_NO_TAKEOVER` | unset; set it to keep running when the mouse moves |
| `LETMEDIVE_VOICE` | on; `off` starts with the microphone muted |
| `LETMEDIVE_STT` | `auto` (Apple, then cloud); `apple` or `cloud` forces one |
| `LETMEDIVE_LOCALE` | the Mac's language, such as `en-US` |
| `LETMEDIVE_STT_MODEL` | `openai/gpt-audio-1.5`, used only for the cloud fallback |

## Where things live

| Path | What it does |
|---|---|
| `src/agent/session.rs` | The loop: look, stream the model, act, repeat |
| `src/agent/llm.rs` | Streaming client that hands over tool calls as soon as their arguments are complete |
| `src/agent/tools.rs` | The tool schema the model sees, and parsing its calls |
| `src/agent/worker.rs` | The one thread that touches the Mac: observations and actions |
| `src/agent/stt.rs` | The cloud transcriber for when on-device speech isn't available |
| `src/mac/` | Accessibility, ScreenCaptureKit, synthetic input, microphone, takeover watcher |
| `native/ear.swift` | Microphone capture, Apple speech recognition, and phrase detection |
| `src/ui/` | GPUI command bar, overlay, message bubbles, and AppKit tweaks |
| `scripts/bundle.sh` | Builds and signs `Letmedive.app` |

## Known limits

- Without a Developer ID certificate the app is signed for this Mac only;
  another Mac's Gatekeeper will refuse it.
- It can only control the main display.
- It only reads the frontmost app's accessibility tree; anything else it finds
  from the screenshot.
- Speech becomes text before it reaches the agent; Skydive streams audio
  tokens straight into its model, and no model on OrcaRouter does that yet.
- The cloud fallback waits for a pause before it transcribes a phrase, so
  words don't appear live the way they do with Apple's recognizer.
- It doesn't talk back yet; its replies are written on screen.
