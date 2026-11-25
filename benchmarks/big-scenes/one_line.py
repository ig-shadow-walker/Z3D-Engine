"""Prints a benchmark run's JSON result as one short line (for quick comparisons)."""

import json
import sys

for line in sys.stdin:
    if not line.startswith("{"):
        continue
    r = json.loads(line)
    print(
        f"{r['frame_ms']['mean']:7.2f} ms ({1000 / r['frame_ms']['mean']:4.0f} fps)  p99 {r['frame_ms']['p99']:6.2f}  "
        f"main {r['main_ms']['mean']:6.2f}  render {r['render_ms']['mean']:6.2f}  gpu wait {r['gpu_wait_ms']['mean']:6.2f}  {r['bound']:<6}  load {r['load_s']:.2f} s  shadowed point/spot {r.get('shadowed_lights')}"
        + (f"  physics {r['physics']} {r['physics_ms']['mean']:.2f} ms (p99 {r['physics_ms']['p99']:.2f}), fell through {r['fell_through']}, mean speed {r['mean_speed']:.3f} m/s" if r.get('physics_ms') else ""),
        end="",
    )
