# Model notes

Facts about the model that drive Letmedive, measured on 2026-12-18 through
OrcaRouter (`https://api.orcarouter.ai/v1`) with
`deepseek/deepseek-v4.1-flash-1214` (DeepSeek's computer-use model).

## Click coordinates: use 0–1000 normalized, not pixels

With thinking off, the model does not reliably answer in screenshot pixels. It
falls back to a 0–1000 grid, which it seems to have been trained on. Telling it
to use 0–1000 makes it consistent and accurate.

The probe image is 400×200 px with a "Search" button at x 250–370, y 80–120,
so its center is (310, 100). Rerun with `scripts/probe_coords.py`.

| Click tool description | Thinking | Answers | Verdict |
|---|---|---|---|
| "x,y in screenshot pixel coordinates" | off | (779, 516) | 0–1000 grid; maps to (312, 103), on target, but not what we asked for |
| "x,y in screenshot pixel coordinates" | off | (779, 105), (389, 121) | mixed units; the second misses the button |
| "x,y in screenshot pixel coordinates" | on | (351, 110) | pixels, inside the button |
| "normalized 0–1000 on both axes" | off | (778, 494), (776, 492) | consistent; maps to (311, 99), dead center |
| "normalized 0–1000 on both axes" | on | (777, 500), (781, 503), (777, 500) | consistent; 200–350 characters of reasoning, about 0.2 s slower (2026-12-19) |

What Letmedive does with this:

- The `x`/`y` parameters of every pointer tool are 0–1000 on both axes, where
  (0, 0) is the screen's top-left and (1000, 1000) is its bottom-right. The
  tool descriptions and the system prompt say so.
- The executor maps them to screen points:
  `x_pt = display.x + x / 1000 * display.width` (same for y). Screenshot size
  and Retina scale don't matter, because the grid is relative to the image.
- Each accessibility element in the observation lists its center on the same
  grid, such as `[12] button "Search" @(778,494)`, so the model can relate
  elements to what it sees.
- Clicking by element id is preferred; coordinates are the fallback for
  canvases, video, and anything missing from the accessibility tree.
- Thinking is off by default for speed. The settings window can turn it on;
  with the 0–1000 tool description it stays on the grid, so the probe found
  no reason to change the convention.

## Speed

Time to first token was 0.7–1.2 s per step with one screenshot, with thinking
off or on. A whole step (stream plus tool call) finished in about 1.2 s.

## API behavior

- Images work in `user` messages over Chat Completions (`image_url` with a
  base64 data URL).
- `{"thinking": {"type": "disabled"}}` passes through OrcaRouter and turns off
  `reasoning_content`.
- Streamed tool calls arrive by `index`; the client runs each one as soon as
  its JSON arguments are complete.
