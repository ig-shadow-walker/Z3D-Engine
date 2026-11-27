// z3d's runtime for three.js games: the game's clock. Written by `z3d new`; `z3d skills update`
// keeps it in step with z3d (files you change here are kept).
//
// The game's systems run once a tick with `time.delta`, the game's clock: slowed by hitstops
// and slow motion, stopped while paused. `time.feelDelta` is the same clock without its speed,
// for feedback that must keep moving through a hitstop (a flash fading, a camera punch).
// While z3d controls the clock (`z3d pause`, `z3d step`, playtests) the game only moves when
// stepped, exactly 1/60 of a second a step, so the same steps give the same result.

// One step of game time while z3d controls the clock.
export const STEP = 1 / 60;

export interface Time {
  // Seconds of game time this tick (0 during a full hitstop).
  readonly delta: number;
  // Seconds of game time since the game started.
  readonly elapsed: number;
  // Seconds this tick without the game's speed: keeps going through hitstops.
  readonly feelDelta: number;
  // Seconds since the game started, without the game's speed.
  readonly feelElapsed: number;
  // Ticks since the game started.
  readonly tick: number;
}

export class Clock implements Time {
  delta = 0;
  elapsed = 0;
  feelDelta = 0;
  feelElapsed = 0;
  tick = 0;
  // The game's own speed: 1 normal, 0.5 slow motion. Hitstops come on top.
  speed = 1;
  // Set by z3d: the game moves only when z3d steps it.
  controlled = false;
  // The game paused itself (a pause menu): ticks keep coming with no time.
  paused = false;
  private hitstopLeft = 0;
  private hitstopSpeed = 0;

  // Stops (speed 0) or slows the game's clock for `seconds` of real time: a hitstop, on heavy
  // hits (about 0.05 for a light hit, 0.1 to 0.15 for a heavy one). Overlapping hitstops last
  // until the longest ends.
  hitstop(seconds: number, speed = 0): void {
    this.hitstopSpeed = this.hitstopLeft > 0 ? Math.min(this.hitstopSpeed, speed) : speed;
    this.hitstopLeft = Math.max(this.hitstopLeft, seconds);
  }

  // Seconds of hitstop left (0 when none).
  hitstopRemaining(): number {
    return Math.max(0, this.hitstopLeft);
  }

  // Advances one tick by `realSeconds` (clamped, so a stalled tab doesn't jump the game).
  advance(realSeconds: number): void {
    const real = this.paused ? 0 : Math.min(Math.max(realSeconds, 0), 0.25);
    let speed = this.speed;
    if (this.hitstopLeft > 0) {
      speed = this.hitstopSpeed;
      this.hitstopLeft -= real;
    }
    this.feelDelta = real;
    this.feelElapsed += real;
    this.delta = real * speed;
    this.elapsed += this.delta;
    this.tick += 1;
  }
}
