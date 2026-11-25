"""Where the time goes in a big-scenes trace (Bevy's Chrome trace format).

Adds up the time of every span (systems, schedules, render passes) over the last half of
the run, which is the measured part, and prints the most expensive per frame. A span's
time includes the spans inside it.

Usage: python3 summarise_trace.py traces/<scene>.json [how many to show]
"""

import json
import re
import sys
from collections import defaultdict

path = sys.argv[1]
show = int(sys.argv[2]) if len(sys.argv) > 2 else 30

events = []
with open(path) as f:
    for line in f:
        line = line.strip().rstrip(",")
        if not line.startswith("{") or '"ph":"M"' in line:
            continue
        try:
            e = json.loads(line)
        except json.JSONDecodeError:
            continue
        if e.get("ph") in ("B", "E"):
            events.append(e)
if not events:
    sys.exit("no spans in the trace")

start, end = events[0]["ts"], events[-1]["ts"]
half = start + (end - start) / 2

totals = defaultdict(float)
counts = defaultdict(int)
stacks = defaultdict(list)
frames = 0


def clean(name):
    name = re.sub(r'^system: name="(.*)"$', r"\1", name)
    name = re.sub(r"\b[a-z_]+::", "", name)  # module paths
    return name


for e in events:
    key = (e["pid"], e["tid"])
    if e["ph"] == "B":
        stacks[key].append(e)
    elif stacks[key]:
        b = stacks[key].pop()
        if b["ts"] < half:
            continue
        name = clean(b["name"])
        totals[name] += e["ts"] - b["ts"]
        counts[name] += 1
        if name == "Main app":
            frames += 1

frames = frames or max(counts.get(n, 0) for n in ("schedule{name=Main}", "Main"))
print(f"{path}: {frames} frames; time per frame (ms), spans inside others counted in both")
for name, total in sorted(totals.items(), key=lambda kv: -kv[1])[:show]:
    print(f"{total / 1000 / max(frames, 1):9.3f}  x{counts[name] / max(frames, 1):<6.1f} {name[:110]}")
