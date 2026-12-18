"""Probe which click-coordinate convention a model follows.

Usage: ORCAROUTER_API_KEY=... DESC="<click tool description>" \
  python3 -I scripts/probe_coords.py scripts/probe_coords.png <model> ['{"thinking":{"type":"disabled"}}']

The test image is 400x200 with a "Search" button spanning x 250-370, y 80-120
(center 310,100). A pixel answer lands inside that box; a 0-1000 normalized
answer is near (775, 500). See docs/MODEL_NOTES.md.
"""
import base64, json, os, sys, time, urllib.request
img = base64.b64encode(open(sys.argv[1], "rb").read()).decode()
model = sys.argv[2]
extra = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
tools = [{"type": "function", "function": {"name": "click", "description": os.environ.get("DESC","Click at x,y in screenshot pixel coordinates."),
          "parameters": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}}, "required": ["x", "y"]}}}]
body = {"model": model, "stream": True, "tools": tools, "messages": [
    {"role": "system", "content": "You operate a computer. Act with tools."},
    {"role": "user", "content": [{"type": "text", "text": "Click the Search button."},
                                 {"type": "image_url", "image_url": {"url": "data:image/png;base64," + img}}]}]}
body.update(extra)
req = urllib.request.Request("https://api.orcarouter.ai/v1/chat/completions", json.dumps(body).encode(),
    {"Authorization": "Bearer " + os.environ["ORCAROUTER_API_KEY"], "Content-Type": "application/json"})
t0 = time.time(); first = None; args = ""; name = ""; text = ""; reasoning = 0
try:
    with urllib.request.urlopen(req, timeout=90) as r:
        for line in r:
            line = line.decode().strip()
            if not line.startswith("data:"): continue
            d = line[5:].strip()
            if d == "[DONE]": break
            v = json.loads(d)
            for c in v.get("choices", []):
                delta = c.get("delta", {})
                if first is None and delta: first = time.time() - t0
                reasoning += len(delta.get("reasoning_content") or "")
                text += delta.get("content") or ""
                for tc in delta.get("tool_calls") or []:
                    name += (tc.get("function") or {}).get("name") or ""
                    args += (tc.get("function") or {}).get("arguments") or ""
except urllib.error.HTTPError as e:
    print("HTTP", e.code, e.read()[:500].decode()); sys.exit(1)
print(f"model={model} extra={extra} ttft={first and round(first,2)}s total={round(time.time()-t0,2)}s reasoning_chars={reasoning}")
print("tool:", name, args, "| text:", text[:200])
