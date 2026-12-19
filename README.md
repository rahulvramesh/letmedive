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
   in the bar as you speak. If the Mac can't recognize speech on device,
   Letmedive cuts the audio into phrases itself and sends each one to
   `openai/gpt-audio-1.5` for a transcript (about 1.5 s). The Swift side lives
   in `native/ear.swift`; `build.rs` compiles it into the binary.
2. **It starts before you finish talking.** At each short pause, such as a
   comma, what you have said so far starts a task: "Open TextEdit, make a new
   document, and…" opens TextEdit while you are still saying the rest. The
   agent starts on what is already clear but holds off on typing, sending,
   or choosing anything your next words could change. Each later pause
   updates the task, and the finished phrase replaces it.
3. **It sees the screen as a live stream.** ScreenCaptureKit streams the main
   display at up to 15 fps and always holds the newest frame. Grabbing a
   screenshot costs nothing, and frame arrival times show when the screen has
   settled after an action, so no fixed sleeps are needed. Letmedive's own
   windows are left out of the capture.
4. **It reads what's clickable.** The accessibility tree of the frontmost
   window becomes a numbered list (`[12] button "Search" @(778,494)`) in about
   10–100 ms. Chrome and Electron apps get their web accessibility switched on
   first.
5. **The model acts.** Each step sends the screenshot and the element list.
   The reply streams, and each tool call runs the moment its arguments are
   complete, while the rest of the reply is still arriving. Coordinates use a
   0–1000 grid; [docs/MODEL_NOTES.md](docs/MODEL_NOTES.md) shows why pixels
   don't work with this model.
6. **You see everything.** A click-through overlay draws Letmedive's cursor
   (a black dart like Skydive's) gliding along an arc, a scan line when it
   looks, and a ripple and spark burst on each click. When it has something
   to tell you, it writes it in a bubble at a spot it picks, dark on
   bright screens and light on dark ones. A task's result shows as a small
   caption just above the bar, as wide as the bar. Either closes on your
   next request, after 12 s, or with its ×.
7. **It can show instead of doing.** Ask where something is and it draws on
   the screen: a hand-drawn circle, arrow, box, or underline with a label,
   or a yellow sticky note. The cursor traces each stroke. Drawings stay
   until you ask it to clear them, or until you hover one and click its ×.
8. **It checks before anything you can't take back.** Before it sends,
   posts, buys, pays, or permanently deletes, a card above the bar names the
   action and counts down a few seconds. Cancel stops the task; "Do it now"
   skips the wait. Clicking a button labelled Send, Buy, Delete Permanently,
   and similar forces the card even if the model forgot to ask.
9. **Your input always wins.** Buttons, links, and tabs are pressed through
   accessibility, so your pointer never moves. Other clicks borrow the pointer
   for a few milliseconds and put it back. When you move the mouse or type,
   the agent pauses mid-action, dims its cursor, and carries on 1.2 s after
   you stop, looking at the screen again first. A paused sentence resumes
   where it left off. Esc twice stops it.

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

`scripts/bundle.sh --universal` builds one app for both Apple silicon and
Intel Macs and zips it as `dist/Letmedive.zip`. To run that zip on another
Mac without a Developer ID signature, unzip it, move `Letmedive.app` to
Applications, and clear the download flag once, since Gatekeeper refuses
apps Apple hasn't notarized:

```sh
xattr -dr com.apple.quarantine /Applications/Letmedive.app
```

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
- Like Skydive, it remembers what you asked in the last few minutes, so
  follow-ups work: "work out 123 times 45", then "write that number on my
  screen". After 5 minutes without a request it starts fresh. Only each
  request and how it ended carry over, not old screenshots, so requests
  stay small.
- **⌥D** or the mic button mutes or opens the microphone.
- **Esc Esc** or **⌥Esc** stops it. Moving the mouse or typing pauses it.
- The **sliders** button in the bar opens Settings: how fast it moves
  (Deliberate, Balanced, or Fast; a change applies at once, even mid-task)
  and your custom instructions, such as "Use Apple Mail for email", one per
  row, with × to remove one and a field to add one. Letmedive follows them
  in every task.
- Say things like "move slower from now on", "always use Chrome", or "show
  your messages in blue" to change its settings; spoken instructions show
  up in the same list.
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
| `LETMEDIVE_NO_TAKEOVER` | unset; set it to keep running when you move the mouse or type |
| `LETMEDIVE_VOICE` | on; `off` starts with the microphone muted |
| `LETMEDIVE_STT` | `auto` (Apple, then cloud); `apple` or `cloud` forces one |
| `LETMEDIVE_LOCALE` | the Mac's language, such as `en-US` |
| `LETMEDIVE_STT_MODEL` | `openai/gpt-audio-1.5`, used only for the cloud fallback |

Letmedive changes these keys in the same file itself when you ask it to:

| Key | What it does |
|---|---|
| `instructions` | Custom instructions, one per line, added to every request |
| `action_speed` | `deliberate`, `balanced` (default), or `fast`: cursor speed, typing pace, and how long the review card waits (6, 4, or 3 s) |
| `reply_background`, `reply_text` | Bubble colors, such as `#1e3a8a`; empty picks by contrast |

## Where things live

| Path | What it does |
|---|---|
| `src/agent/session.rs` | The loop: look, stream the model, act, repeat |
| `src/agent/llm.rs` | Streaming client that hands over tool calls as soon as their arguments are complete |
| `src/agent/tools.rs` | The tool schema the model sees, and parsing its calls |
| `src/agent/worker.rs` | The one thread that touches the Mac: observations, actions, pausing, and review |
| `src/agent/settings.rs` | Personal settings the agent can change |
| `src/agent/stt.rs` | The cloud transcriber for when on-device speech isn't available |
| `src/mac/` | Accessibility, ScreenCaptureKit, synthetic input, microphone, takeover watcher |
| `native/ear.swift` | Microphone capture, Apple speech recognition, and phrase detection |
| `src/ui/` | GPUI command bar, overlay, drawings, message bubbles, review card, and AppKit tweaks |
| `scripts/bundle.sh` | Builds and signs `Letmedive.app` |

## Known limits

- Without a Developer ID certificate the app is signed for this Mac only;
  another Mac's Gatekeeper will refuse it.
- It can only control the main display.
- Pausing when you type needs Input Monitoring; without it, only mouse
  movement pauses the agent.
- It only reads the frontmost app's accessibility tree; anything else it finds
  from the screenshot.
- Speech becomes text before it reaches the agent; Skydive streams audio
  tokens straight into its model, and no model on OrcaRouter does that yet.
- The cloud fallback transcribes at pauses, so your words show up about
  1.5 s after each pause instead of live as with Apple's recognizer.
- It doesn't talk back yet; its replies are written on screen.
