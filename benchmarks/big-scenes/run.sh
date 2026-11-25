#!/bin/zsh
# Runs the big-scene benchmark: every scene (or the ones named), a few rounds each, and
# prints the median of each number. Results also go to benchmarks/big-scenes/results/.
#
# Usage: benchmarks/big-scenes/run.sh [--rounds N] [--look realistic|toon] [--level high|desktop|handheld|mobile]
#                                      [--physics avian|rapier|jolt|physx] [scene ...]
#        benchmarks/big-scenes/run.sh --trace scene    (where the time goes, system by system)
# Scenes: instances objects moving lights physics characters city

set -u
HERE=${0:A:h}
ROUNDS=3
TRACE=0
PHYSICS=rapier
export BENCH_LOOK=realistic BENCH_LEVEL=high
SCENES=()
while (( $# )); do
  case $1 in
    --rounds) ROUNDS=$2; shift 2 ;;
    --look) BENCH_LOOK=$2; shift 2 ;;
    --level) BENCH_LEVEL=$2; shift 2 ;;
    --trace) TRACE=1; shift ;;
    --physics) PHYSICS=$2; shift 2 ;;
    *) SCENES+=$1; shift ;;
  esac
done
(( ${#SCENES} )) || SCENES=(instances objects moving lights physics characters city)
export PATH="$HOME/.cargo/bin:$PATH"
cd "$HERE" || exit 1
# Point the benchmark at this engine, its Bevy fork and the fork's patches: the engine's own
# [patch.crates-io] list with absolute paths, plus z3d_engine itself.
ENGINE=${HERE:h:h}
mkdir -p .cargo
{
  print "# Written by run.sh from the engine's Cargo.toml; not committed (paths are this machine's)."
  print "[patch.crates-io]"
  print "z3d_engine = { path = \"$ENGINE/crates/z3d_engine\" }"
  awk '/^\[patch.crates-io\]/{f=1;next} /^\[/{f=0} f && /path =/' "$ENGINE/Cargo.toml" | sed "s|path = \"\.\./|path = \"${ENGINE:h}/|"
} > .cargo/config.toml
# The fox model is Bevy's test asset, from the Bevy fork next to this engine.
mkdir -p assets/models && cp -n ../../../ZettaBevy/assets/models/animated/Fox.glb assets/models/ 2>/dev/null

if (( TRACE )); then
  cargo build -q --release --no-default-features --features trace,$PHYSICS || exit 1
  mkdir -p traces
  for scene in $SCENES; do
    print -u2 "Tracing $scene ($BENCH_LOOK, $BENCH_LEVEL)..."
    rm -f trace-*.json
    BENCH_SCENE=$scene BENCH_FRAMES=300 ./target/release/z3d-big-scenes-bench 2>/dev/null | grep '^{'
    mv trace-*.json "traces/$scene.json"
    python3 -I "$HERE/summarise_trace.py" "traces/$scene.json"
  done
  exit 0
fi

cargo build -q --release --no-default-features --features $PHYSICS || exit 1
RESULTS="$HERE/results/$BENCH_LOOK-$BENCH_LEVEL-$PHYSICS"
mkdir -p "$RESULTS"
for scene in $SCENES; do rm -f "$RESULTS/$scene.jsonl"; done
for round in $(seq 1 $ROUNDS); do
  for scene in $SCENES; do
    print -u2 "Round $round/$ROUNDS: $scene ($BENCH_LOOK, $BENCH_LEVEL)"
    BENCH_SCENE=$scene ./target/release/z3d-big-scenes-bench 2>/dev/null | grep '^{' >> "$RESULTS/$scene.jsonl"
  done
done

python3 -I - "$RESULTS" $SCENES <<'EOF'
import json, os, statistics, sys
results, scenes = sys.argv[1], sys.argv[2:]
print(f"{'scene':<11} {'visible':>8} {'load s':>7} {'frame ms':>9} {'p99 ms':>7} {'fps':>6} {'main ms':>8} {'render ms':>9} {'GPU wait':>9}  limited by")
for scene in scenes:
    path = os.path.join(results, f"{scene}.jsonl")
    runs = [json.loads(l) for l in open(path)] if os.path.exists(path) else []
    if not runs:
        print(f"{scene:<11} no result (it failed; run it alone to see why)")
        continue
    med = lambda f: statistics.median(f(r) for r in runs)
    frame = med(lambda r: r["frame_ms"]["mean"])
    bound = statistics.mode(r["bound"] for r in runs)
    print(f"{scene:<11} {med(lambda r: r['visible']):>8.0f} {med(lambda r: r['load_s']):>7.2f} {frame:>9.2f} "
          f"{med(lambda r: r['frame_ms']['p99']):>7.2f} {1000/frame:>6.0f} {med(lambda r: r['main_ms']['mean']):>8.2f} "
          f"{med(lambda r: r['render_ms']['mean']):>9.2f} {med(lambda r: r['gpu_wait_ms']['mean']):>9.2f}  {bound}")
EOF
