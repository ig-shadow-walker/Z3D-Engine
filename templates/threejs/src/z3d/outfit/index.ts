// z3d's runtime for three.js games: outfits. A character dressed on the Zetta 3D platform comes
// with an outfit config (how each garment hangs, where it's held, what it may not pass through),
// and its cloth moves with exactly the solver the Zetta web platform runs (the files beside this
// one are Zetta's loader, copied as it is).
//
// It's automatic: a model whose GLB carries its config (every `z3d zetta import` of a dressed
// character does) wears it from the tick after it's added to the game's scene. The game only
// loads, adds and animates the model as it would any other; this file is downloaded then, and
// never by a game without such a model.
//
//   const gltf = await new GLTFLoader().loadAsync("models/generated/witch.glb");
//   hero.add(gltf.scene);                                  // that's all it takes
//   const outfit = outfitOf(game, gltf.scene);             // once worn (null before, or none)
//   outfit?.reset();                // after a teleport (jumps of over 0.75 m are caught anyway)
//   outfit && (outfit.enabled = false);   // held on the body (a cutscene); true lets it go again
//   outfit?.remove();               // the GLB's own garment meshes come back
//   await wornOutfit(game, gltf.scene);   // waits for it (null: the model has no cloth to wear)
//
// Not automatic: a model whose config is only in a sidecar file (the scene can't tell where a
// model was loaded from), so `wearOutfit(game, gltf.scene, "models/witch.glb")` reads
// `models/witch.outfit.json`. `wearOutfit` on a model that already wears one swaps it.
// `{ outfits: false }` in `Game.create`'s options turns the automatic part off for the game;
// `model.userData.Outfit = { enabled: false }` before adding it, for one model.
//
// How closely the cloth meets the skin: it's kept off the character's real skin, as the pose bends
// it, and off what's worn under it. `skin_contact` says how much work that may be: "full", "light"
// (about half of it, for phones), "off" (only the solids on the bones), or "automatic" (light where
// the game is played with a finger, full elsewhere; the default). For the game, in `Game.create`'s
// options: `{ skinContact: "light" }`. For one model, before adding it: `model.userData.Outfit =
// { skin_contact: "full" }`. While it runs: `outfit.skinContact = "off"`.
//
// Where the config comes from: the GLB itself when it carries one (`z3d zetta import` puts it in
// the scene's extras as `zettaOutfit`, which three.js's GLTFLoader leaves on the scene's
// `userData`), otherwise the sidecar beside the model, `<stem>.outfit.json` next to `<stem>.glb`
// in public/. No config at all is no error: `wearOutfit` gives null.
//
// How it runs: once a tick, in the game's late phase (`game.late`), so after every `game.each`
// system (the game's animation mixers included) and before the frame is drawn: the cloth
// follows this tick's pose. Each cloth garment's mesh is hidden and drawn by a copy that is an
// ordinary SkinnedMesh on the garment's handles (`<mesh>__cloth`, a child of the model's root).
// A walk played on the spot can set `outfit.travel` (how far the character has really moved,
// in scene units) so the cloth still streams back, as the platform's preview does.

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import { component } from "../world";
import { parseOutfitConfig, OutfitConfigError, type OutfitConfig } from "./config";
import { createClothRuntime } from "./cloth-runtime";
import { createOutfitRuntime, SKIN_CONTACTS, type OutfitPartStatus, type OutfitRuntime, type SkinContact } from "./runtime";

export { parseOutfitConfig, serializeOutfitConfig, OutfitConfigError, OUTFIT_FORMAT, OUTFIT_VERSION, type OutfitConfig, type OutfitGarment, type OutfitCollider, type ClothSettings } from "./config";
export { createOutfitRuntime, SKIN_CONTACTS, type OutfitRuntime, type OutfitPartStatus, type SkinContact } from "./runtime";
export { clothDraw, setClothDraw, type ClothDraw } from "./cloth-draw-choice";
export { clothCopyOf, isClothSource, setShownAsMeant, shownAsMeant } from "./flags";

/** The key a GLB's scene extras carry its outfit config under (`gltf.scene.userData.zettaOutfit`). */
export const EMBEDDED_KEY = "zettaOutfit";

/** The `Outfit` component the model's root has (`z3d query "Outfit"`; `enabled` can be set). */
export interface OutfitComponent {
  /** Where the config came from: the sidecar's path in public/, or "embedded". */
  file: string;
  /** Every garment in the config: its name, its node, and how it follows the body (rigid, skinned or cloth). */
  garments: { name: string; mesh: string; attach: string }[];
  /** `false` holds the cloth where the body carries it (not stepped); `true` lets it go again. */
  enabled: boolean;
  /** How closely the cloth meets the skin: "automatic", "full", "light" or "off". Set it by `outfit.skinContact` once worn. */
  skin_contact: SkinContact;
}

/** What an outfit is doing (the `OutfitStatus` component; the outfit sets it while the game is developed). */
export interface OutfitStatus {
  /** Cloth parts simulated (meshes of cloth garments with something free on them). */
  cloths: number;
  /** Each cloth part: its garment and mesh, its points, handles, held and free handles, and how far its free handles hang from where the body carries them (metres). */
  parts: { garment: string; mesh: string; points: number; handles: number; held: number; free: number; smooth: boolean; swing: number; swing_most: number }[];
  /** The config's solids: hulls and capsules. */
  colliders: number;
  /** Ticks the cloth has been stepped, and the last step's cost in milliseconds. */
  steps: number;
  step_ms: number;
  /** Times it was put back on the body (`reset()`). */
  resets: number;
}

/** A model's outfit, worn: `wearOutfit` gives it. */
export class Outfit {
  /** How far the character has really moved, in scene units, when a walk plays on the spot (null: it moves through the world itself). */
  travel: THREE.Vector3 | null = null;
  readonly data: OutfitComponent;
  readonly status: OutfitStatus;
  removed = false;

  constructor(
    readonly game: Game,
    /** The model's root the outfit is worn on (the GLB's scene). */
    readonly root: THREE.Object3D,
    readonly config: OutfitConfig,
    public runtime: OutfitRuntime,
    file: string,
    skinContact: SkinContact = "automatic",
  ) {
    this.data = component<OutfitComponent>(root, "Outfit", {
      file,
      garments: config.garments.map((garment) => ({ name: garment.name, mesh: garment.mesh, attach: garment.attach })),
      enabled: true,
      skin_contact: skinContact,
    });
    this.status = component<OutfitStatus>(root, "OutfitStatus", { cloths: runtime.cloths, parts: [], colliders: config.colliders.length, steps: 0, step_ms: 0, resets: 0 });
    this.describe();
  }

  /** `false` holds the cloth where the body carries it (a cutscene, a pose held for a picture); `true` lets it go again. */
  get enabled(): boolean {
    return this.data.enabled !== false;
  }

  set enabled(on: boolean) {
    this.data.enabled = on;
  }

  /** How closely the cloth meets the skin. Changing it makes the cloth again, back on the body and still. */
  get skinContact(): SkinContact {
    return this.data.skin_contact;
  }

  set skinContact(contact: SkinContact) {
    if (!SKIN_CONTACTS.includes(contact)) throw new Error(`skin contact is one of ${SKIN_CONTACTS.join(", ")} (not ${String(contact)})`);
    if (this.removed || contact === this.data.skin_contact) return;
    this.data.skin_contact = contact;
    this.runtime.dispose();
    this.runtime = createClothRuntime(this.root, this.config, contact);
    this.describe();
  }

  /** Drops the cloth back onto the body, still: after the character was moved somewhere by hand, or a clip was cut to another. */
  reset(): void {
    if (this.removed) return;
    this.runtime.reset(this.travel ? { travel: this.travel } : {});
    this.status.resets += 1;
  }

  /** One tick of the cloth (the game's late phase calls it). */
  step(delta: number): void {
    if (this.removed) return;
    if (!this.enabled) {
      // Held: dropped onto the body each tick, so it goes where the body carries it.
      this.runtime.reset(this.travel ? { travel: this.travel } : {});
      return;
    }
    const started = performance.now();
    this.runtime.step(delta, this.travel ? { travel: this.travel } : {});
    this.status.steps += 1;
    this.status.step_ms = performance.now() - started;
  }

  /** Brings `status.parts` up to date. */
  describe(): void {
    this.status.parts = (this.runtime.describe?.() ?? []).map((part: OutfitPartStatus) => ({
      garment: part.garment,
      mesh: part.mesh,
      points: part.points,
      handles: part.handles,
      held: part.held,
      free: part.free,
      smooth: part.smooth,
      swing: part.swing,
      swing_most: part.swingMost,
    }));
  }

  /** Takes the outfit off: the GLB's own garment meshes are drawn again. */
  remove(): void {
    if (this.removed) return;
    this.removed = true;
    this.runtime.dispose();
    const list = outfitsOf(this.game);
    const at = list.indexOf(this);
    if (at >= 0) list.splice(at, 1);
    if (this.root.userData.Outfit === this.data) delete this.root.userData.Outfit;
    if (this.root.userData.OutfitStatus === this.status) delete this.root.userData.OutfitStatus;
  }
}

const worn = new WeakMap<Game, Outfit[]>();

/** Every outfit worn in `game` (the one late system steps them all, in the order worn). */
export function outfitsOf(game: Game): Outfit[] {
  let list = worn.get(game);
  if (!list) {
    const outfits: Outfit[] = [];
    list = outfits;
    worn.set(game, outfits);
    game.late((time) => {
      for (const outfit of outfits.slice()) {
        outfit.step(time.delta);
        if (import.meta.env.DEV) outfit.describe();
      }
    });
  }
  return list;
}

/** The outfit worn on `root` or a node under it (one worn automatically included), or null. */
export function outfitOf(game: Game, root: THREE.Object3D): Outfit | null {
  for (const outfit of outfitsOf(game)) {
    for (let at: THREE.Object3D | null = outfit.root; at; at = at.parent) if (at === root) return outfit;
  }
  return null;
}

/**
 * Waits until `root` (or a node under it) wears its outfit, and gives it; null when the model
 * carries no outfit config, or nothing in it is cloth (checked for up to `seconds`).
 */
export async function wornOutfit(game: Game, root: THREE.Object3D, seconds = 10): Promise<Outfit | null> {
  if (!embeddedOutfit(root)) return outfitOf(game, root);
  const until = performance.now() + seconds * 1000;
  for (;;) {
    const outfit = outfitOf(game, root);
    if (outfit || performance.now() > until) return outfit;
    await new Promise((done) => setTimeout(done, 50));
  }
}

/** The outfit config a loaded model carries in its scene's extras: on `root` or the nearest node under it that has one. */
export function embeddedOutfit(root: THREE.Object3D): { node: THREE.Object3D; raw: unknown } | null {
  let found: { node: THREE.Object3D; raw: unknown } | null = null;
  const look = (node: THREE.Object3D) => {
    if (found) return;
    const raw = node.userData?.[EMBEDDED_KEY];
    if (raw && typeof raw === "object") found = { node, raw };
    else for (const child of node.children) look(child);
  };
  look(root);
  return found;
}

/** The sidecar beside a model: `models/witch.glb` → `models/witch.outfit.json`. */
export function sidecarOf(model: string): string {
  const [path, query = ""] = model.split(/(?=[?#])/, 2);
  return path.replace(/\.(glb|gltf)$/i, "") + ".outfit.json" + query;
}

/**
 * The sidecar's config, or null when there's none. A file that's there but isn't an outfit
 * config (or is from a newer version) throws, saying so.
 */
async function fetchSidecar(path: string): Promise<unknown | null> {
  let response: Response;
  try {
    response = await fetch(path, { headers: { Accept: "application/json" } });
  } catch {
    return null;
  }
  if (!response.ok) return null;
  const text = await response.text();
  try {
    return JSON.parse(text);
  } catch {
    // A development server answers a missing file with the page itself: no sidecar.
    if (/^\s*</.test(text)) return null;
    throw new OutfitConfigError(`${path} isn't JSON`);
  }
}

/** The skin contact asked for `node`: by its own `userData.Outfit`, or the nearest above it that says, or the game's. */
function contactFor(game: Game, node: THREE.Object3D): SkinContact {
  for (let at: THREE.Object3D | null = node; at; at = at.parent) {
    const asked = (at.userData?.Outfit as Partial<OutfitComponent> | undefined)?.skin_contact;
    if (asked === undefined) continue;
    if (SKIN_CONTACTS.includes(asked)) return asked;
    throw new Error(`its Outfit's skin_contact is one of ${SKIN_CONTACTS.join(", ")} (not ${String(asked)})`);
  }
  return game.skinContact;
}

/**
 * Wears the outfit of the model at `root` (a loaded GLB's scene, in the scene already and posed
 * as the game poses it): its config from the GLB (`userData.zettaOutfit`) or from the sidecar
 * beside `model` (its path in public/, `models/witch.glb` → `models/witch.outfit.json`). Gives
 * null when the model has no outfit, or none of its garments is cloth.
 */
export async function wearOutfit(game: Game, root: THREE.Object3D, model?: string): Promise<Outfit | null> {
  const embedded = embeddedOutfit(root);
  let raw: unknown = embedded?.raw ?? null;
  let file = "embedded";
  if (raw === null && model) {
    file = sidecarOf(model);
    raw = await fetchSidecar(file);
  }
  if (raw === null) return null;
  let config: OutfitConfig;
  try {
    config = parseOutfitConfig(raw);
  } catch (error) {
    throw new Error(`the outfit ${file === "embedded" ? "in the model" : file} can't be read: ${error instanceof Error ? error.message : String(error)}`);
  }
  // The config's units are those of the node that carries it (the GLB's scene).
  const on = embedded?.node ?? root;
  const contact = contactFor(game, on);
  // Another outfit on the same model is taken off first.
  for (const outfit of outfitsOf(game).slice()) if (outfit.root === on) outfit.remove();
  const runtime = await createOutfitRuntime(on, config, contact);
  if (runtime.cloths === 0) {
    runtime.dispose();
    return null;
  }
  const outfit = new Outfit(game, on, config, runtime, file, contact);
  outfitsOf(game).push(outfit);
  if (import.meta.env.DEV) (await import("./agent")).install(game);
  return outfit;
}
