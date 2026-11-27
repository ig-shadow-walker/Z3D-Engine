// z3d's runtime for three.js games: seeded random numbers. Use these, never Math.random, so
// playtests (which seed the game) give the same result every run.

export class Random {
  private state: number;

  constructor(seed: number) {
    this.state = seed >>> 0;
  }

  // Starts the numbers again from `seed`.
  seed(seed: number): void {
    this.state = seed >>> 0;
  }

  // A number from 0 (included) to 1 (not included). (mulberry32)
  next(): number {
    this.state = (this.state + 0x6d2b79f5) >>> 0;
    let t = this.state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }

  // A number from `min` to `max`.
  range(min: number, max: number): number {
    return min + (max - min) * this.next();
  }

  // A whole number from `min` to `max`, both included.
  int(min: number, max: number): number {
    return Math.floor(this.range(min, max + 1));
  }

  // True with chance `p` (0 to 1).
  chance(p: number): boolean {
    return this.next() < p;
  }

  // One of the items.
  pick<T>(items: readonly T[]): T {
    return items[Math.floor(this.next() * items.length)];
  }

  // The items in a random order (a new array).
  shuffle<T>(items: readonly T[]): T[] {
    const out = items.slice();
    for (let i = out.length - 1; i > 0; i--) {
      const j = Math.floor(this.next() * (i + 1));
      [out[i], out[j]] = [out[j], out[i]];
    }
    return out;
  }
}
