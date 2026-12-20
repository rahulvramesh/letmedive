# Letmedive feature guide

Start with a button you don't recognize. Point at it and ask **"What does this do?"** Letmedive can explain it without clicking it.

[Install Letmedive](../README.md#install) · [Download v0.4.0](https://github.com/rahulvramesh/letmedive/releases/tag/v0.4.0) · [Keyboard shortcuts](#keyboard-shortcuts)

| Watch on macOS | What to look for | Availability |
| --- | --- | --- |
| [Point and Talk · 12 seconds](videos/point-and-talk.mp4) | [Identify a button](#point-and-talk) without knowing its name | v0.4.0 |
| [Voice and desktop control · 1:51](demo.mp4) | [Draw on the screen](#draw-on-the-screen), [review a send](#review-a-send), then dictate in TextEdit | v0.4.0, recorded with an earlier layout |
| [Interactive bubbles · 11 seconds](videos/interactive-bubbles.mp4) | [Copy a color and pin the palette](#interactive-response-bubbles) while asking another question | Unreleased preview |

## Point and Talk

Open Calculator on the main display. Hover over **%** before you start speaking. A purple ring marks the spot Letmedive uses for your question. You can move the pointer away while it thinks.

For a typed request, press **⌥Space**, type the question, hover over the button, then press **Return**. For a spoken request with two locations, say "Move this over there" and move the pointer to the destination before you finish speaking.

[<img src="images/point-and-talk.png" width="320" alt="Letmedive circles the percent key in Calculator and explains how it works">](videos/point-and-talk.mp4)

[Watch the Calculator demo](videos/point-and-talk.mp4). The recording uses prerecorded speech.

## Talk or type a task

![The command bar with the input field, settings and microphone controls](images/bar.png)

Try **"Open Safari and search for ramen in Tokyo."** Letmedive uses its own cursor to show where it plans to click. The command bar stays at the top of the screen. You can speak or type a correction while the task runs.

On macOS 26 or later, live on-device recognition can start a task during a short pause. Try "Open TextEdit, make a new document…" and then dictate the text. If on-device recognition is unavailable, Letmedive can send audio phrases to a cloud transcription service. Use **⌥D** to mute the microphone if you prefer typing.

**Follow up without repeating yourself.** Ask "What's 123 times 45?" and then "Write that number on my screen." Letmedive carries recent requests and their outcomes into the next task, without the old screenshots. Five minutes of inactivity clears that context.

## Draw on the screen

Ask **"Show me where to sign in, but don't click anything."** Letmedive can circle a control, draw an arrow, box or underline, or leave a note. Hover over a drawing and click **×** to remove it, or say "Clear the drawings."

![A circle around the search field, an arrow pointing to Sign in and a note on the map](images/drawing.png)

## Review a send

![A send review showing the message, countdown, Cancel and Do it now](images/review.png)

The review card gives you a few seconds to cancel a send, post, purchase, payment or permanent deletion. **The action proceeds when the countdown ends.** Click **Cancel** to stop the task or **Do it now** to skip the wait.

To take over during an ordinary task, move the mouse or type. With Input Monitoring enabled, Letmedive pauses, checks the screen again and resumes about 1.2 seconds after you stop. To stop it completely, press **⌥Esc**.

[Watch the full desktop demo](demo.mp4). Look for the drawing at 0:15, the review countdown at 0:35 and TextEdit at 1:35.

## Settings and permissions

Click the **sliders** in the bar. Choose **Deliberate**, **Balanced** or **Fast** to change cursor and typing speed, even during a task. Add a custom instruction like "Use Apple Mail for email" to apply it to future tasks. Click **×** next to an instruction to remove it.

| Model | Permissions |
| --- | --- |
| ![Provider, model search and thinking controls](images/settings-model.png) | ![Required and optional permissions with their current status](images/settings-permissions.png) |
| Click **Model** to choose a provider, search for a model and set its thinking level. The next request uses your selection. | Enable **Accessibility** to control apps and **Screen Recording** to see the display. **Microphone** and **Input Monitoring** are optional. |

Providers include OrcaRouter, OpenAI, OpenRouter, DeepSeek, Gemini, OpenCode Go, Ollama and custom OpenAI-compatible endpoints. Choose a vision model for tasks that depend on screen content. The model receives screenshots and a list of accessible controls.

**Updates:** Click the version in the sliders card to check for a release. When an update is available, click **Update to** followed by the new version to install it.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| ⌥Space | Focus the bar to type a request |
| Return | Submit the request using the current pointer position |
| ⌥D | Mute or unmute the microphone |
| ⌥Esc | Stop the task, even without Input Monitoring |
| Esc twice | Stop the task with Input Monitoring enabled |

## Interactive response bubbles

> **Unreleased preview.** These controls aren't in v0.4.0. The video shows the Mac app with simulated model responses.

[![A pinned color palette stays visible beside the answer to a new calculation](images/pinned-palette.png)](videos/interactive-bubbles.mp4)

[Watch the narrated bubble demo](videos/interactive-bubbles.mp4). Try **"Make a coastal sunset palette."** Click a swatch row to copy its hex code, or **Copy all** to copy every color with its name. The same row controls work for translations and comparisons when the model returns labeled values.

Click **More** to expand a long answer, scroll to read the rest, and click **Less** to shrink it. **Copy** includes text outside the visible area. Hovering or expanding pauses the timer. **Pin** keeps one reply in the top-right corner across tasks until you click **×** or pin another reply.

<img src="images/email-draft.png" width="460" alt="An email draft with Copy, Less, Edit in Mail, Pin and close controls">

For an email draft, **Edit in Mail** opens the body in your default mail app. You choose the recipients, edit the message and send it yourself.
