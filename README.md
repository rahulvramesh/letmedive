# Letmedive

Type what you want and Letmedive does it on your Mac while you watch, in the
spirit of OpenAI's Skydive. It sees the screen, reads every app's
accessibility tree, and clicks and types for you with its own cursor. Your
mouse stays yours.

Built in Rust with [GPUI](https://www.gpui.rs) (Zed's GPU UI framework). The
default model is `deepseek/deepseek-v4.1-flash-1214` through OrcaRouter, which
DeepSeek trained for computer use.

## How it works

1. **It sees the screen as a live stream.** ScreenCaptureKit streams the main
   display at up to 15 fps and always holds the newest frame. Grabbing a
   screenshot costs nothing, and frame arrival times show when the screen has
   settled after an action, so no fixed sleeps are needed. Letmedive's own
   windows are left out of the capture.
2. **It reads what's clickable.** The accessibility tree of the frontmost
   window becomes a numbered list (`[12] button "Search" @(778,494)`) in about
   10–100 ms. Chrome and Electron apps get their web accessibility switched on
   first.
3. **The model acts.** Each step sends the screenshot and the element list.
   The reply streams, and each tool call runs the moment its arguments are
   complete, while the rest of the reply is still arriving. Coordinates use a
   0–1000 grid; [docs/MODEL_NOTES.md](docs/MODEL_NOTES.md) shows why pixels
   don't work with this model.
4. **You see everything.** A click-through overlay draws Letmedive's cursor
   gliding along an arc with a trail, a scan line when it looks, sparks while
   it thinks, a ripple and spark burst on each click, and labeled highlights
   when it teaches instead of doing.
5. **Your input always wins.** Buttons, links, and tabs are pressed through
   accessibility, so your pointer never moves. Other clicks borrow the pointer
   for a few milliseconds and put it back. Moving your mouse or pressing Esc
   twice stops the agent.

## Run it

```sh
mkdir -p ~/.config/letmedive
printf %s "$ORCAROUTER_API_KEY" > ~/.config/letmedive/api_key
cargo run --release
```

Grant Accessibility and Screen Recording when macOS asks: System Settings →
Privacy & Security, then allow your terminal, or the app if you bundle it.
Esc Esc needs Input Monitoring; ⌥Esc works without it.

- **⌥Space** opens the command bar from any app. Type a request and press
  Return. Typing while it works changes its direction.
- **Esc Esc**, **⌥Esc**, or moving your mouse stops it.
- `letmedive --task "open Safari and search for GPUI"` runs one task in the
  terminal and prints every step with timings.
- `letmedive --probe` prints what the model would see and saves the
  screenshot to `/tmp/letmedive-probe.jpg`.

### Settings

Environment variables take precedence over `~/.config/letmedive/config.json`
(keys `base_url`, `api_key`, `model`, `extra_body`).

| Variable | Default |
|---|---|
| `LETMEDIVE_BASE_URL` | `https://api.orcarouter.ai/v1` (any OpenAI-compatible API) |
| `LETMEDIVE_API_KEY`, `ORCAROUTER_API_KEY` | also read from `~/.config/letmedive/api_key` |
| `LETMEDIVE_MODEL` | `deepseek/deepseek-v4.1-flash-1214` |
| `LETMEDIVE_EXTRA_BODY` | `{"thinking":{"type":"disabled"}}` |
| `LETMEDIVE_NO_TAKEOVER` | unset; set it to keep running when the mouse moves |

## Where things live

| Path | What it does |
|---|---|
| `src/agent/session.rs` | The loop: look, stream the model, act, repeat |
| `src/agent/llm.rs` | Streaming client that hands over tool calls as soon as their arguments are complete |
| `src/agent/tools.rs` | The tool schema the model sees, and parsing its calls |
| `src/agent/worker.rs` | The one thread that touches the Mac: observations and actions |
| `src/mac/` | Accessibility, ScreenCaptureKit, synthetic input, takeover watcher |
| `src/ui/` | GPUI command bar, overlay, and AppKit tweaks |

## Known limits

- It runs from a terminal, so macOS attributes permissions to the terminal. A
  signed `.app` bundle comes next.
- It can only control the main display.
- It only reads the frontmost app's accessibility tree; anything else it finds
  from the screenshot.
- Voice isn't built yet.
