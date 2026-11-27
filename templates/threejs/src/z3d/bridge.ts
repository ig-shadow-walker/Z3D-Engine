// z3d's runtime for three.js games: the bridge z3d's commands use while the game is
// developed (pictures, queries, pausing and stepping, presses, playtests). Loaded only in
// development (`import.meta.env.DEV`): `z3d build --target web` leaves it out, and checks.

import * as THREE from "three/webgpu";
import { STEP } from "./clock";
import type { Game } from "./game";
import { find, snapshot } from "./world";

const MARKER = "z3d-bridge";

type Params = Record<string, unknown>;

function status(game: Game) {
  return {
    controlled: game.clock.controlled,
    paused: game.clock.controlled || game.clock.paused,
    game_time: game.clock.elapsed,
    frame: game.frame,
    tick: game.clock.tick,
    steps_left: 0,
    hitstop: game.clock.hitstopRemaining(),
  };
}

// A value as z3d writes it: `2.0`, `true`, `"text"`, `Visibility::Hidden`, `[1, 2]`,
// `Vec3 { x: 1.0, y: 2.0, z: 0.0 }`.
function parseValue(text: unknown): unknown {
  if (typeof text !== "string") return text;
  const t = text.trim();
  try {
    return JSON.parse(t);
  } catch {
    // Not JSON.
  }
  const struct = t.match(/^[A-Za-z_][\w:]*\s*(\{[\s\S]*\})$/);
  const body = struct ? struct[1] : t.startsWith("{") ? t : null;
  if (body) {
    try {
      return JSON.parse(body.replace(/([{,]\s*)([A-Za-z_]\w*)\s*:/g, '$1"$2":'));
    } catch {
      // Not a struct either.
    }
  }
  const path = t.split("::");
  return path[path.length - 1];
}

function setPath(target: Record<string, unknown>, path: string[], value: unknown): void {
  let at: Record<string, unknown> = target;
  for (const key of path.slice(0, -1)) {
    if (typeof at[key] !== "object" || at[key] === null) throw new Error(`there's no \`${key}\``);
    at = at[key] as Record<string, unknown>;
  }
  const last = path[path.length - 1];
  const current = at[last];
  if (current !== null && typeof current === "object" && typeof value === "object" && value !== null) {
    Object.assign(current, value);
  } else {
    at[last] = value;
  }
}

function setLive(game: Game, params: Params) {
  const address = String(params.address);
  const component = String(params.component);
  const field = params.field ? String(params.field).split(".").filter((f) => f) : [];
  const value = parseValue(params.value);
  const target = find(game.scene, game.camera, address);
  if (!target) throw new Error(`nothing is at ${address}`);
  if (target instanceof HTMLElement) {
    if (component === "Text") target.textContent = String(value);
    else throw new Error(`an element's text is its Text; ${component} can't be set`);
  } else if (target instanceof THREE.Object3D) {
    if (component === "Transform") {
      const parts: Record<string, Record<string, unknown>> = {
        translation: target.position as unknown as Record<string, unknown>,
        rotation: target.quaternion as unknown as Record<string, unknown>,
        scale: target.scale as unknown as Record<string, unknown>,
      };
      if (field.length === 0) throw new Error("say which part: Transform.translation, Transform.rotation or Transform.scale");
      const part = parts[field[0]];
      if (!part) throw new Error(`Transform has translation, rotation and scale, not ${field[0]}`);
      if (field.length === 1) Object.assign(part, value);
      else setPath(part, field.slice(1), value);
      target.updateMatrixWorld();
    } else if (component === "Visibility") {
      target.visible = value === "Visible" || value === true || value === "Inherited";
    } else {
      const data = target.userData[component] as Record<string, unknown> | undefined;
      if (!data) throw new Error(`${address} has no ${component}`);
      if (field.length === 0) Object.assign(data, value);
      else setPath(data, field, value);
    }
  } else {
    const data = target as Record<string, unknown>;
    if (field.length === 0) Object.assign(data, value);
    else setPath(data, field, value);
  }
  return { address, component, field: field.join("."), value: JSON.stringify(value) };
}

function percentiles(list: number[]) {
  if (list.length === 0) return null;
  const sorted = list.slice().sort((a, b) => a - b);
  const at = (p: number) => sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  return { average: list.reduce((a, b) => a + b, 0) / list.length, p50: at(0.5), p95: at(0.95), p99: at(0.99), worst: sorted[sorted.length - 1] };
}

export function install(game: Game): void {
  const api = {
    marker: MARKER,
    ready: true,
    hello: () => ({ backend: game.backend, frame: game.frame, ready: true }),
    clock: (params: Params) => {
      const action = params.action as string | undefined;
      if (action === "pause") game.clock.controlled = true;
      else if (action === "resume") game.clock.controlled = false;
      else if (action === "step") {
        game.clock.controlled = true;
        const steps = Math.max(0, Number(params.steps ?? 1));
        for (let i = 0; i < steps; i++) game.tick(STEP);
        game.draw();
      }
      return status(game);
    },
    seed: (params: Params) => {
      game.random.seed(Number(params.seed ?? 0));
      return { seed: Number(params.seed ?? 0) };
    },
    input: (params: Params) => {
      const action = String(params.action ?? "press");
      const input = String(params.input ?? "");
      if (action === "release_all") {
        game.input.releaseAll();
        return { input: "" };
      }
      if (action === "release") {
        game.input.release(input);
        return { input };
      }
      const raw = params.value;
      const value = Array.isArray(raw) ? { x: Number(raw[0] ?? 0), y: Number(raw[1] ?? 0) } : typeof raw === "number" ? { x: raw, y: 0 } : { x: 1, y: 0 };
      game.input.press(input, Math.max(1, Number(params.hold ?? 1)), value);
      return { input };
    },
    actionsSet: (params: Params) => {
      const v = (params.value as number[] | undefined) ?? [0, 0];
      game.input.setStick(String(params.stick ?? "left"), { x: Number(v[0] ?? 0), y: Number(v[1] ?? 0) });
      return { stick: params.stick };
    },
    world: () => snapshot(game.scene, game.camera),
    // How often each sound has played, for playtests' expect_sound: the game's `Audio` state
    // (the z3d-threejs-audio skill's `Sound` keeps it), by sound name.
    audio: () => {
      const audio = find(game.scene, game.camera, "Audio") as { played?: Record<string, number> } | undefined;
      return { played: audio && !(audio instanceof THREE.Object3D) && !(audio instanceof HTMLElement) ? (audio.played ?? {}) : {} };
    },
    setLive: (params: Params) => setLive(game, params),
    click: (params: Params) => {
      const address = String(params.entity);
      const target = find(game.scene, game.camera, address);
      if (!(target instanceof HTMLElement)) throw new Error(`${address} isn't an element marked data-z3d (only those can be clicked)`);
      target.click();
      return { clicked: address, how: target.tagName.toLowerCase() };
    },
    hold: (params: Params) => {
      game.holdDrawing = params.on === true;
      return { held: game.holdDrawing };
    },
    draw: (params: Params) => {
      game.resize();
      // `z3d shot --from x,y,z --at x,y,z`: the picture from there, the camera put back after.
      const from = params.from as number[] | null | undefined;
      const at = (params.at as number[] | null | undefined) ?? [0, 0, 0];
      if (from) {
        const position = game.camera.position.clone();
        const rotation = game.camera.quaternion.clone();
        game.camera.position.set(from[0], from[1], from[2]);
        game.camera.lookAt(at[0], at[1], at[2]);
        game.camera.updateMatrixWorld();
        game.draw();
        game.camera.position.copy(position);
        game.camera.quaternion.copy(rotation);
        game.camera.updateMatrixWorld();
      } else {
        game.draw();
      }
      return { frame: game.frame };
    },
    profile: (params: Params) => {
      if (params.reset) {
        game.stats.reset();
        return {};
      }
      const seconds = (performance.now() - game.stats.since) / 1000;
      const frame = percentiles(game.stats.frames);
      const update = percentiles(game.stats.updates);
      const render = percentiles(game.stats.draws);
      // What holds the frame rate: the game's own code, the screen's refresh (the browser waits
      // for it), or the GPU (frames slower than the refresh with little CPU work).
      let limitedBy: string | null = null;
      if (frame && update && render) {
        const cpu = update.average + render.average;
        const refresh = [1000 / 240, 1000 / 144, 1000 / 120, 1000 / 90, 1000 / 75, 1000 / 60, 1000 / 30];
        const atRefresh = refresh.some((ms) => Math.abs(frame.p50 - ms) < ms * 0.04);
        if (update.average > frame.average * 0.5) limitedBy = "update";
        else if (atRefresh && cpu < frame.p50 * 0.6) limitedBy = "display";
        else if (frame.average > cpu * 2) limitedBy = "gpu";
      }
      return {
        frames: game.stats.frames.length,
        frames_per_second: game.stats.frames.length / Math.max(seconds, 0.001),
        scene_entities: snapshot(game.scene).length,
        entities: snapshot(game.scene, game.camera).length,
        update_ms: update,
        render_ms: render,
        frame_ms: frame,
        backend: game.backend,
        limited_by: limitedBy,
        draw_calls: game.drawCalls,
        triangles: game.triangles,
      };
    },
  };
  (window as unknown as { __z3d: typeof api }).__z3d = api;
}
