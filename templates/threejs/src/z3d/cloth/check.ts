// z3d's runtime for three.js games: the parts of `z3d cloth` that need no cloth in the game
// (reading cloth files, the wind). Only loaded while the game is developed: by the cloth
// module's own commands (agent.ts), and by z3d's bridge for a game that has no cloth yet.

import type { Table } from "../terrain/toml";
import { checkCloth, rounded } from "./def";
import { Wind, wind } from "./wind";

type Params = Record<string, unknown>;

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * `cloth_check` with `files` (each `path` and `source`): reads cloth files as the game would;
 * each one's error. With `wind` (z3d.toml's `[wind]` table), also what's wrong with that.
 */
export function clothCheck(params: Params): unknown {
  if (!Array.isArray(params.files)) throw new Error("give the cloth `files`, each with its `path` and `source`");
  const result: Params = {
    files: (params.files as (Params | null)[]).map((file) => {
      const path = typeof file?.path === "string" ? file.path : "";
      try {
        return { path, error: null, ...checkCloth(typeof file?.source === "string" ? file.source : "") };
      } catch (error) {
        return { path, error: message(error), files: [] };
      }
    }),
  };
  if (params.wind !== undefined && params.wind !== null) {
    try {
      if (!isTable(params.wind)) throw new Error("[wind]: a table");
      Wind.fromTable(params.wind as Table);
      result.wind = null;
    } catch (error) {
      result.wind = message(error);
    }
  }
  return result;
}

/** The game's wind as `z3d cloth` shows it. */
export function describeWind(): unknown {
  return {
    direction: wind.direction.toArray().map(rounded),
    speed: rounded(wind.speed),
    gusts: rounded(wind.gusts),
    gust_seconds: rounded(wind.gust_seconds),
    turbulence: rounded(wind.turbulence),
    drift: rounded(wind.drift),
  };
}

/** `cloth_set`'s `wind`: any of its values. Throws what's wrong, changing nothing. */
export function changeWind(change: Params): void {
  const next = new Wind().copy(wind);
  for (const [key, value] of Object.entries(change)) {
    const number = (): number => {
      if (typeof value !== "number") throw new Error(`wind ${key}: a number`);
      return value;
    };
    if (key === "direction") {
      const parts = Array.isArray(value) ? value.filter((v): v is number => typeof v === "number") : [];
      if (parts.length !== 3) throw new Error("wind direction: three numbers, such as [1, 0, 0]");
      next.direction.set(parts[0], parts[1], parts[2]);
    } else if (key === "speed") next.speed = number();
    else if (key === "gusts") next.gusts = number();
    else if (key === "gust_seconds") next.gust_seconds = number();
    else if (key === "turbulence") next.turbulence = number();
    else if (key === "drift") next.drift = number();
    else throw new Error(`the wind has no \`${key}\`: it has direction, speed, gusts, gust_seconds, turbulence and drift`);
  }
  const problem = next.problem();
  if (problem) throw new Error(`wind ${problem}`);
  wind.copy(next);
}

/** Whether `value` is a table of values (`cloth_set`'s `wind`). */
export function isTable(value: unknown): value is Params {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const NO_CLOTH = "the game has no cloth: add one with `await Cloth.add(physics, object, { file })` (from src/z3d/cloth; see the z3d-threejs-cloth skill)";

/** What a game with no cloth answers z3d's cloth commands (`cloth`, `cloth_set`, `cloth_check`). */
export function withoutCloth(name: string, params: Params): unknown {
  if (name === "cloth_check") return clothCheck(params);
  if (typeof params.entity === "string") throw new Error(`${params.entity} has no Cloth`);
  if (name === "cloth_set") {
    if (typeof params.show === "boolean") throw new Error(NO_CLOTH);
    if (!isTable(params.wind)) throw new Error("give `show` (true or false), `wind`, or `entity` with `reset` or `enabled`");
    changeWind(params.wind);
  }
  return { cloths: [], wind: describeWind(), shown: false };
}
