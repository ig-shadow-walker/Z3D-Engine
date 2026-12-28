// z3d's runtime for three.js games: what z3d's tools ask the running game about outfits. Only
// loaded while the game is developed.
//
// Every outfit's model root also has the `Outfit` and `OutfitStatus` components, which
// `z3d query` and `z3d describe` read (`z3d query "Outfit"`), and `Outfit.enabled` can be set.
//
// - `outfit` (`{ entity: "<address>" }` for one) → every outfit: its model's address, where its
//   config came from, its garments, whether it's enabled, and its status (each cloth part's
//   handles, held and free, and how far its free cloth hangs from the body).
// - `outfit_set` with `entity` and `reset` (true), `enabled` (true/false) or `skin_contact`
//   ("automatic", "full", "light" or "off").

import * as THREE from "three/webgpu";
import type { Game } from "../game";
import { addressOf, find } from "../world";
import { outfitsOf, type Outfit, type SkinContact } from "./index";

type Params = Record<string, unknown>;

const installed = new WeakSet<Game>();

function one(game: Game, address: string): Outfit {
  const found = find(game.scene, game.camera, address);
  if (!(found instanceof THREE.Object3D)) throw new Error(`nothing is at ${address}`);
  // The model's root, or anything above or below it.
  const outfit = outfitsOf(game).find((o) => {
    let hit = false;
    found.traverseAncestors((up) => (hit ||= up === o.root));
    o.root.traverseAncestors((up) => (hit ||= up === found));
    return hit || o.root === found;
  });
  if (!outfit) throw new Error(`${address} wears no outfit`);
  return outfit;
}

function describe(game: Game, only: Outfit | null): unknown {
  const outfits = outfitsOf(game)
    .filter((outfit) => only === null || outfit === only)
    .map((outfit) => {
      outfit.describe();
      return {
        address: addressOf(outfit.root, game.scene),
        file: outfit.data.file,
        enabled: outfit.enabled,
        skin_contact: outfit.skinContact,
        garments: outfit.data.garments,
        ...outfit.status,
      };
    });
  return { outfits };
}

/** Makes the game answer z3d's outfit commands (once for a game). */
export function install(game: Game): void {
  if (installed.has(game)) return;
  installed.add(game);
  game.commands.set("outfit", (params: Params) => describe(game, typeof params.entity === "string" ? one(game, params.entity) : null));
  game.commands.set("outfit_set", (params: Params) => {
    if (typeof params.entity !== "string") throw new Error("give `entity` (the model's address) with `reset`, `enabled` or `skin_contact`");
    const outfit = one(game, params.entity);
    if (params.reset === true) outfit.reset();
    else if (typeof params.enabled === "boolean") outfit.enabled = params.enabled;
    else if (typeof params.skin_contact === "string") outfit.skinContact = params.skin_contact as SkinContact;
    else throw new Error("give `reset` (true), `enabled` (true or false) or `skin_contact` (automatic, full, light or off)");
    return describe(game, outfit);
  });
}
