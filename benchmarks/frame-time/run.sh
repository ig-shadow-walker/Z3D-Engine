#!/bin/zsh
# Compares game performance across export settings.
#
# Builds the benchmark game once per setting (Apple Silicon, with `z3d build`), keeps each
# app, then runs all of them in alternating rounds, so heat build-up or background
# activity doesn't favour one setting. Prints the median of each setting's runs.
#
# Usage: benchmarks/frame-time/run.sh [rounds]     (default: 3 rounds)
# Results also go to benchmarks/frame-time/results/.

set -u
ROUNDS=${1:-3}
HERE=${0:A:h}
ENGINE=${HERE:h:h}
export PATH="$HOME/.cargo/bin:$PATH"
# Share the engine's build folder so the engine isn't compiled from scratch for each setting.
export CARGO_TARGET_DIR="$ENGINE/target"

# name | z3d build flags
CONFIGS=(
  "none|--strip off --lto off --codegen-units 16 --panic unwind"
  "strip|--strip on --lto off --codegen-units 16 --panic unwind"
  "panic-abort|--strip off --lto off --codegen-units 16 --panic abort"
  "one-unit|--strip off --lto off --codegen-units 1 --panic unwind"
  "thin-lto|--strip off --lto thin --codegen-units 16 --panic unwind"
  "fat-lto|--strip off --lto fat --codegen-units 16 --panic unwind"
  "recommended|--strip on --lto off --codegen-units 1 --panic abort"
)

(cd "$ENGINE" && cargo build -q -p z3d_cli) || exit 1
Z="$ENGINE/target/debug/z3d"
RESULTS="$HERE/results"
rm -rf "$RESULTS" && mkdir -p "$RESULTS/apps"
cd "$HERE" || exit 1

for entry in $CONFIGS; do
  name=${entry%%|*}; flags=(${(s: :)${entry#*|}})
  print -u2 "Building $name ($flags)..."
  start=$(date +%s)
  "$Z" build --target macos --chip apple-silicon $flags --json > "$RESULTS/$name.build.json" 2> "$RESULTS/$name.build.log" \
    || { print -u2 "Build failed for $name; see $RESULTS/$name.build.log"; exit 1; }
  print "$(( $(date +%s) - start ))" > "$RESULTS/$name.build-seconds"
  cp -R "dist/macos/apple-silicon/Z3d Frame Time Bench.app" "$RESULTS/apps/$name.app"
done

for round in $(seq 1 $ROUNDS); do
  for entry in $CONFIGS; do
    name=${entry%%|*}
    print -u2 "Round $round/$ROUNDS: $name"
    "$RESULTS/apps/$name.app/Contents/MacOS/z3d-frame-time-bench" 2>/dev/null | grep '^{' >> "$RESULTS/$name.runs.jsonl"
  done
done

python3 -I - "$RESULTS" ${CONFIGS%%|*} <<'EOF'
import json, os, statistics, sys
results, names = sys.argv[1], sys.argv[2:]
def median(name, group, key):
    runs = [json.loads(l) for l in open(os.path.join(results, f"{name}.runs.jsonl"))]
    return statistics.median(r[group][key] for r in runs), len(runs)
base_frame, _ = median("none", "frame_ms", "mean")
base_cpu, _ = median("none", "cpu_work_ms", "mean")
print(f"{'setting':<12} {'frame ms':>9} {'vs none':>8} {'p99 ms':>8} {'CPU work ms':>12} {'vs none':>8} {'size MB':>8} {'build s':>8} runs")
for name in names:
    frame, runs = median(name, "frame_ms", "mean")
    p99, _ = median(name, "frame_ms", "p99")
    cpu, _ = median(name, "cpu_work_ms", "mean")
    app = os.path.join(results, "apps", f"{name}.app")
    size = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(app) for f in fs) / 1048576
    build = open(os.path.join(results, f"{name}.build-seconds")).read().strip()
    print(f"{name:<12} {frame:9.3f} {100*(frame/base_frame-1):+7.1f}% {p99:8.3f} {cpu:12.3f} {100*(cpu/base_cpu-1):+7.1f}% {size:8.1f} {build:>8} {runs}")
EOF
