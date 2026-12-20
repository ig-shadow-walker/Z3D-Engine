// z3d's runtime for three.js games: what `z3d cloth` and playtests' cloth steps ask the
// running game. Only loaded while the game is developed; the answers have the same shape as
// Z3D's engine gives.
//
// - `cloth` (`{ entity: "<address>" }` for one) → every cloth (its file and mesh, what
//   simulates it, its vertices, how many are held, its colliders, how stretched it is, how
//   fast it moves, whether it has settled, how many vertices are inside its body shapes, or
//   why it can't run), the wind, and whether cloth is drawn over the game. For one cloth,
//   also its collider shapes and the fitted ones as `[[collider]]` lines of a cloth file.
// - `cloth_set` with `show` (true/false: draw cloth over the game), `wind` (any of
//   `direction`, `speed`, `gusts`, `gust_seconds`, `turbulence`, `drift`), or `entity` with
//   `reset` (true) or `enabled` (true/false).
// - `cloth_check` with `files` (each `path` and `source`): reads cloth files as the game
//   would; each one's error.

import * as THREE from "three/webgpu";
import { addressOf, find } from "../world";
import { changeWind, clothCheck, describeWind, isTable } from "./check";
import { toDef } from "./colliders";
import { colliderToml, rounded } from "./def";
import type { Cloth, Cloths } from "./index";

type Params = Record<string, unknown>;

const installed = new WeakSet<Cloths>();

class Agent {
  constructor(private readonly cloths: Cloths) {}

  /** The cloth on the object at `address`. */
  private one(address: string): Cloth {
    const game = this.cloths.physics.game;
    const found = find(game.scene, game.camera, address);
    if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${address}`);
    const cloth = this.cloths.list.find((c) => c.anchor === found || c.object === found);
    if (!cloth) throw new Error(`${address} has no Cloth`);
    return cloth;
  }

  private describe(only: Cloth | null): unknown {
    const scene = this.cloths.physics.game.scene;
    const cloths = this.cloths.list
      .filter((cloth) => only === null || cloth === only)
      .map((cloth) => {
        const status = cloth.status;
        const one: Record<string, unknown> = {
          address: addressOf(cloth.anchor, scene),
          file: cloth.file,
          mesh: cloth.mesh,
          sim: cloth.sim,
          enabled: cloth.enabled,
          ready: status.ready,
          error: status.error,
          solver: status.solver,
          vertices: status.vertices,
          shown_vertices: status.shown_vertices,
          triangles: status.triangles,
          pinned: status.pinned,
          loose: status.loose,
          colliders: status.colliders,
          world: status.world,
          self_distance: rounded(status.self_distance),
          stretch: rounded(status.stretch),
          mean_stretch: rounded(status.mean_stretch),
          speed: rounded(status.speed),
          settled: status.settled,
          asleep: status.asleep,
          inside_body: status.inside_body,
          steps: status.steps,
        };
        const live = cloth.live;
        if (live) {
          one.area = rounded(live.model.area);
          one.weight = rounded(live.model.mass);
          if (only !== null) {
            const fitted: string[] = [];
            one.shapes = live.colliders.map((collider) => {
              const def = toDef(collider.bone, collider.shape, collider.offset, collider.rotation);
              if (collider.fitted) fitted.push(colliderToml(def));
              return { bone: def.bone, shape: def.shape, radius: rounded(def.radius), length: rounded(def.length), size: def.size.map(rounded), offset: def.offset.map(rounded), rotation: def.rotation.map(rounded), fitted: collider.fitted };
            });
            one.fitted_toml = fitted.join("\n");
          }
        }
        return one;
      });
    return { cloths, wind: describeWind(), shown: this.cloths.shown };
  }

  cloth(params: Params): unknown {
    return this.describe(typeof params.entity === "string" ? this.one(params.entity) : null);
  }

  /** Returns what `cloth` does afterwards (for the entity, when one was given). */
  async set(params: Params): Promise<unknown> {
    let did = false;
    if (typeof params.show === "boolean") {
      await this.cloths.show(params.show);
      did = true;
    }
    if (isTable(params.wind)) {
      changeWind(params.wind);
      did = true;
    }
    let only: Cloth | null = null;
    if (typeof params.entity === "string") {
      const cloth = this.one(params.entity);
      if (params.reset === true) cloth.reset();
      else if (typeof params.enabled === "boolean") cloth.enabled = params.enabled;
      else throw new Error("give `reset` (true) or `enabled` (true or false)");
      only = cloth;
      did = true;
    }
    if (!did) throw new Error("give `show` (true or false), `wind`, or `entity` with `reset` or `enabled`");
    return this.describe(only);
  }
}

/** Makes the game answer z3d's cloth commands (once for a game's cloths). */
export function install(cloths: Cloths): void {
  if (installed.has(cloths)) return;
  installed.add(cloths);
  const agent = new Agent(cloths);
  const commands = cloths.physics.game.commands;
  commands.set("cloth", (params) => agent.cloth(params));
  commands.set("cloth_set", (params) => agent.set(params));
  commands.set("cloth_check", (params) => clothCheck(params));
  // A cloth file changed while the game runs starts its cloths again, as in Z3D.
  setInterval(() => void cloths.reread(), 1000);
}
