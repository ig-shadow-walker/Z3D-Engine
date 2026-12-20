// z3d's runtime for three.js games: navigation's settings, z3d.toml's `[navigation]` (the same
// table and keys as Z3D's engine):
//
//   [navigation]
//   cell = 0.2                 # the mesh's detail: cell size (default: half the smallest agent's radius, 0.05 to 0.3)
//   cell_height = 0.1          # vertical detail
//   tile = 64                  # cells per tile side: tiles rebuild on their own when things change
//   bounds = [[-50, -5, -50], [50, 20, 50]]   # where the mesh is (default: around what's walked on)
//   dimensions = 3             # 2 for a top-down game on the XY plane
//
//   [navigation.agents.default] # each kind of agent gets a mesh of its own size
//   radius = 0.4
//   height = 1.8
//   climb = 0.3                # the highest step it walks up
//   slope = 45                 # the steepest slope, in degrees
//   avoid = ["water"]          # areas it never enters
//
//   [navigation.areas]         # areas cost more to cross (1: like plain ground)
//   water = 4.0

import type { Table, Value } from "../terrain/toml";

export type Vec3 = [number, number, number];

/** A kind of agent, from `[navigation.agents.<name>]`: each kind gets a mesh of its own size. */
export interface AgentKind {
  name: string;
  radius: number;
  height: number;
  climb: number;
  slope: number;
  avoid: string[];
}

export interface NavConfig {
  twoD: boolean;
  cell: number;
  cellHeight: number;
  tile: number;
  bounds: [Vec3, Vec3] | null;
  kinds: AgentKind[];
  /** Named areas and their costs: area 1 is the first, and so on (0 is plain ground). */
  areas: [string, number][];
}

const num = (v: Value | undefined): number | undefined => (typeof v === "number" ? v : undefined);

/** Reads `[navigation]` (a parsed table); throws with what's wrong. */
export function readConfig(t: Table): NavConfig {
  const known = ["cell", "cell_height", "tile", "bounds", "dimensions", "agents", "areas"];
  const unknown = Object.keys(t).find((k) => !known.includes(k));
  if (unknown) throw new Error(`[navigation] has no \`${unknown}\`: it has ${known.join(", ")}`);
  let twoD = false;
  if (t.dimensions !== undefined) {
    if (t.dimensions !== 2 && t.dimensions !== 3) throw new Error("[navigation] dimensions is 2 or 3");
    twoD = t.dimensions === 2;
  }
  const kinds: AgentKind[] = [];
  const agents = t.agents;
  if (agents !== undefined) {
    if (typeof agents !== "object" || Array.isArray(agents)) throw new Error("[navigation.agents.<kind>] tables");
    for (const [name, value] of Object.entries(agents)) {
      if (typeof value !== "object" || Array.isArray(value)) throw new Error(`[navigation.agents.${name}] is a table`);
      const a = value as Table;
      const akeys = ["radius", "height", "climb", "slope", "avoid"];
      const bad = Object.keys(a).find((k) => !akeys.includes(k));
      if (bad) throw new Error(`[navigation.agents.${name}] has no \`${bad}\`: it has ${akeys.join(", ")}`);
      const get = (key: string, fallback: number) => {
        if (a[key] === undefined) return fallback;
        const n = num(a[key]);
        if (n === undefined || n < 0) throw new Error(`[navigation.agents.${name}] ${key} is a number, 0 or more`);
        return n;
      };
      const [r, h, c] = twoD ? [16, 1, 0.5] : [0.4, 1.8, 0.3];
      let avoid: string[] = [];
      if (a.avoid !== undefined) {
        if (!Array.isArray(a.avoid) || a.avoid.some((x) => typeof x !== "string")) throw new Error("avoid is a list of areas");
        avoid = a.avoid as string[];
      }
      kinds.push({ name, radius: get("radius", r), height: get("height", h), climb: get("climb", c), slope: get("slope", 45), avoid });
    }
  }
  if (kinds.length === 0) {
    kinds.push(twoD ? { name: "default", radius: 16, height: 1, climb: 0.5, slope: 45, avoid: [] } : { name: "default", radius: 0.4, height: 1.8, climb: 0.3, slope: 45, avoid: [] });
  }
  const areas: [string, number][] = [];
  if (t.areas !== undefined) {
    if (typeof t.areas !== "object" || Array.isArray(t.areas)) throw new Error("[navigation.areas] is a table: name = cost");
    for (const [name, cost] of Object.entries(t.areas)) {
      const c = num(cost);
      if (c === undefined || c < 1) throw new Error(`[navigation.areas] ${name} is a cost, 1 or more`);
      areas.push([name, c]);
    }
    if (areas.length > 14) throw new Error("[navigation.areas] has at most 14 areas");
  }
  for (const k of kinds) {
    const bad = k.avoid.find((a) => !areas.some(([n]) => n === a));
    if (bad) throw new Error(`[navigation.agents.${k.name}] avoid: \`${bad}\` isn't one of [navigation.areas]`);
  }
  const smallest = Math.min(...kinds.map((k) => k.radius));
  let cell: number;
  if (t.cell !== undefined) {
    const c = num(t.cell);
    if (c === undefined || c <= 0) throw new Error("[navigation] cell is a size above 0");
    cell = c;
  } else {
    cell = twoD ? Math.max(smallest / 2, 1e-3) : Math.min(Math.max(smallest / 2, 0.05), 0.3);
  }
  let cellHeight: number;
  if (t.cell_height !== undefined) {
    const c = num(t.cell_height);
    if (c === undefined || c <= 0) throw new Error("[navigation] cell_height is a size above 0");
    cellHeight = c;
  } else {
    cellHeight = twoD ? 0.25 : Math.max(cell / 2, 0.02);
  }
  let tile = 64;
  if (t.tile !== undefined) {
    const n = num(t.tile);
    if (n === undefined || !Number.isInteger(n) || n < 16 || n > 512) throw new Error("[navigation] tile is cells per side, 16 to 512");
    tile = n;
  }
  let bounds: [Vec3, Vec3] | null = null;
  if (t.bounds !== undefined) {
    const pair = t.bounds;
    const usage = "[navigation] bounds = [[min x, y, z], [max x, y, z]] (2D: [[x, y], [x, y]])";
    if (!Array.isArray(pair) || pair.length !== 2) throw new Error(usage);
    const point = (p: Value): Vec3 => {
      if (!Array.isArray(p) || p.some((x) => typeof x !== "number")) throw new Error(usage);
      const l = p as number[];
      if (l.length === 2) return [l[0], l[1], 0];
      if (l.length === 3) return [l[0], l[1], l[2]];
      throw new Error(usage);
    };
    const a = point(pair[0]);
    const b = point(pair[1]);
    bounds = [
      [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.min(a[2], b[2])],
      [Math.max(a[0], b[0]), Math.max(a[1], b[1]), Math.max(a[2], b[2])],
    ];
  }
  return { twoD, cell, cellHeight, tile, bounds, kinds, areas };
}

/** An area's id: 0 for plain ground (`""` or `"ground"`), 1 and up for `[navigation.areas]`. */
export function areaId(config: NavConfig, name: string): number | undefined {
  if (name === "" || name === "ground") return 0;
  const i = config.areas.findIndex(([n]) => n === name);
  return i < 0 ? undefined : i + 1;
}

/** A kind's index by name ("" is the first, `default`). */
export function kindIndex(config: NavConfig, name: string): number | undefined {
  const wanted = name === "" ? "default" : name;
  const i = config.kinds.findIndex((k) => k.name === wanted);
  if (i >= 0) return i;
  return config.kinds.length === 1 && wanted === "default" ? 0 : name === "" ? 0 : undefined;
}

/** A kind's filter: each area's cost, and the area bits it may enter. */
export function filterFor(config: NavConfig, kind: number): { costs: number[]; include: number } {
  const costs = new Array<number>(16).fill(1);
  let include = 0xffff;
  config.areas.forEach(([name, cost], i) => {
    costs[i + 1] = cost;
    if (config.kinds[kind].avoid.includes(name)) include &= ~(1 << (i + 1));
  });
  return { costs, include };
}
