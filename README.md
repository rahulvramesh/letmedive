# Letmedive

Say or type what you want and Letmedive does it on your Mac while you watch,
in the spirit of OpenAI's Skydive. It sees the screen, reads every app's
accessibility tree, and clicks and types for you with its own cursor. Your
mouse stays yours.

[Explore the features with screenshots and videos](docs/FEATURES.md) · [Install](#install) · [Latest release](../../releases/latest)

[![Letmedive demo: it circles the message box, sends a message after a review countdown, remembers the follow-up, and types in TextEdit while you talk](docs/images/demo.gif)](docs/demo.mp4)

*The demo above plays at double speed. [Watch the full 2-minute video with
the spoken requests](docs/demo.mp4).*

Built in Rust with [GPUI](https://www.gpui.rs) (Zed's GPU UI framework). The
default model is `deepseek/deepseek-v4.1-flash-1214` through OrcaRouter, which
DeepSeek trained for computer use.

| ![The compact command bar](docs/images/bar.png) | ![A reply in a bubble above the bar](docs/images/bubble.png) |
|---|---|
| The bar stays small at the top of the screen, like Skydive's, and listens as you talk. | Replies appear in a bubble with a ×, colored to stand out from what's behind it. |
| ![An arrow and a sticky note drawn on a web page](docs/images/drawing.png) | ![The review card counting down before a send](docs/images/review.png) |
| Ask where something is and it draws on the screen. | Before it sends or deletes anything, you get a few seconds to cancel. |

| ![Settings window: provider, model, and thinking](docs/images/settings-model.png) | ![Settings window: permissions with live status](docs/images/settings-permissions.png) |
|---|---|
| Pick a provider and model, and how much it thinks. | Each permission shows whether it's on, with a button to turn it on. |

## Install

You need macOS 14 or later and an API key for
[OrcaRouter](https://orcarouter.ai) or any OpenAI-compatible API that serves
a vision model. Live on-device speech recognition needs macOS 26.

1. Download `Letmedive.zip` from the [latest release](../../releases/latest).
   It runs on both Apple silicon and Intel Macs.
2. Unzip it and move `Letmedive.app` to Applications.
3. The release isn't notarized by Apple yet, so clear the download flag once,
   or Gatekeeper won't open it:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Letmedive.app
   ```

4. Open the app. Its settings window opens on the **Permissions** page.
   Click **Allow…** next to Accessibility and Screen Recording, turn
   Letmedive on in the System Settings list that opens, and the page
   updates by itself. Microphone and Input Monitoring are optional.
5. On the **Model** page, pick a provider, paste your API key, and choose a
   model from the list. You can come back to it from the sliders button in
   the bar.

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
   caption just below the bar, as wide as the bar. Either closes on your
   next request, after 12 s, or with its ×.
7. **It can show instead of doing.** Ask where something is and it draws on
   the screen: a hand-drawn circle, arrow, box, or underline with a label,
   or a yellow sticky note. The cursor traces each stroke. Drawings stay
   until you ask it to clear them, or until you hover one and click its ×.
8. **It checks before anything you can't take back.** Before it sends,
   posts, buys, pays, or permanently deletes, a card below the bar names the
   action and counts down a few seconds. Cancel stops the task; "Do it now"
   skips the wait. Clicking a button labelled Send, Buy, Delete Permanently,
   and similar forces the card even if the model forgot to ask.
9. **Your input always wins.** Buttons, links, and tabs are pressed through
   accessibility, so your pointer never moves. Other clicks borrow the pointer
   for a few milliseconds and put it back. When you move the mouse or type,
   the agent pauses mid-action, dims its cursor, and carries on 1.2 s after
   you stop, looking at the screen again first. A paused sentence resumes
   where it left off. Esc twice stops it.

## Build from source

You need the Xcode 26 command line tools (for the macOS 26 SDK) and Rust
from [rustup](https://rustup.rs).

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

## Use it

- **Talk**, or press **⌥Space** to type a request and press Return. Talking
  or typing while it works changes its direction.
- Point at an item on the main display before you start speaking and ask
  “What does this button do?” or “Translate this.” A purple ring marks the
  spot Letmedive sends with your request. For “Move this over there,” move
  the pointer to the destination before you finish speaking. For typed
  requests, hover over the item when you press Return.
- Like Skydive, it remembers what you asked in the last few minutes, so
  follow-ups work: "work out 123 times 45", then "write that number on my
  screen". After 5 minutes without a request it starts fresh. Only each
  request and how it ended carry over, not old screenshots, so requests
  stay small.
- **⌥D** or the mic button mutes or opens the microphone.
- **Esc Esc** or **⌥Esc** stops it. Moving the mouse or typing pauses it.
- The **sliders** button in the bar opens a small card: the model in use,
  how fast it moves (Deliberate, Balanced, or Fast; a change applies at
  once, even mid-task), and your custom instructions, such as "Use Apple
  Mail for email", one per row, with × to remove one and a field to add
  one. Letmedive follows them in every task.
- Click the **Model** row in that card to open the settings window. Its
  Model page connects to OrcaRouter, OpenAI, OpenRouter, DeepSeek, Gemini,
  OpenCode Go, Ollama, or any OpenAI-compatible address, lists that provider's models
  with search, and sets thinking: Off, Low, Medium, or High, or Off and On
  for DeepSeek models. Letmedive keeps each provider's key and model, so
  switching back restores them. The next request uses the change.
- Its **Permissions** page shows which macOS permissions are on and asks
  for the rest. It opens by itself at launch while one is missing.
- The bar sits at the top of the screen over other apps' toolbars. The
  agent never sees it, since screenshots leave Letmedive's windows out,
  and its clicks pass through the bar to the app underneath.
- Say things like "move slower from now on", "always use Chrome", or "show
  your messages in blue" to change its settings; spoken instructions show
  up in the same list.
- `letmedive --task "open Safari and search for GPUI"` runs one task in the
  terminal and prints every step with timings.
- `letmedive --probe` prints what the model would see and saves the
  screenshot to `/tmp/letmedive-probe.jpg`.

### Settings

Environment variables take precedence over `~/.config/letmedive/config.json`
(keys `base_url`, `api_key`, `model`, `extra_body`, `stt_model`). The settings
window writes the same keys, plus `provider`, `thinking`, and each
provider's key and model.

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

## Releases

Publishing a GitHub release, such as tag `v0.2.0`, runs
[the release workflow](.github/workflows/release.yml) on a macOS 26 runner.
It builds the universal app with `scripts/bundle.sh --universal`, stamps it
with the tag's version, and attaches `Letmedive.zip` to the release. To
rebuild the zip for an existing tag, run the workflow from the Actions tab.

Every release is signed with the same certificate, which the workflow
imports from the `LETMEDIVE_SIGNING_P12` and `LETMEDIVE_SIGNING_PASSWORD`
secrets, so macOS keeps Letmedive's permissions across updates. Without
those secrets, as in a fork, each build gets a one-off certificate instead.

### Updates

Letmedive checks this repository's latest release at launch and every six
hours. When a newer one is out, a card below the bar offers it, and a dot
appears on the sliders button. **Update** downloads `Letmedive.zip`, checks
its signature and version, swaps it in for the running app, and reopens it.
The settings card shows the version; click it to check now.
`LETMEDIVE_UPDATES=off` turns checking off, and `LETMEDIVE_UPDATE_REPO`
points it at another repository.

Coming from 0.2.0 or earlier, macOS asks for Accessibility and Screen
Recording once more, because those builds used one-off certificates. If
Letmedive's switch already shows on but the Permissions page disagrees,
click **Reset and ask again** there.

## Where things live

| Path | What it does |
|---|---|
| `src/agent/session.rs` | The loop: look, stream the model, act, repeat |
| `src/agent/llm.rs` | Streaming client that hands over tool calls as soon as their arguments are complete |
| `src/agent/tools.rs` | The tool schema the model sees, and parsing its calls |
| `src/agent/worker.rs` | The one thread that touches the Mac: observations, actions, pausing, and review |
| `src/agent/settings.rs` | Personal settings the agent can change |
| `src/agent/providers.rs` | The providers the settings window offers, and each one's thinking field |
| `src/agent/stt.rs` | The cloud transcriber for when on-device speech isn't available |
| `src/mac/` | Accessibility, ScreenCaptureKit, synthetic input, microphone, permissions, takeover watcher |
| `native/ear.swift` | Microphone capture, Apple speech recognition, and phrase detection |
| `src/ui/` | GPUI command bar, overlay, drawings, message bubbles, review card, settings card and window, and AppKit tweaks |
| `scripts/bundle.sh` | Builds and signs `Letmedive.app` |
| `src/update.rs` | Finds, downloads, checks, and installs new releases |
| `.github/workflows/release.yml` | Builds the release zip when a GitHub release is published |

## Known limits

- Without a Developer ID certificate the app isn't notarized, so another
  Mac's Gatekeeper refuses it until you clear the download flag.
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

## License

MIT. See [LICENSE](LICENSE).
