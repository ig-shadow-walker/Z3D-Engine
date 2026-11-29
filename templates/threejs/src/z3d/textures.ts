// Textures the way materials read them, as z3d's engine does (its render/textures.rs):
//
// - Colour pictures (map, emissiveMap) read as sRGB; data pictures (normal, roughness,
//   metalness, ambient occlusion) read as raw numbers.
// - Packed textures: many texture sets keep several maps in one picture. Terrain3D's
//   `_nrm_rgh` keeps the normal in RGB and the roughness in alpha; an ORM picture keeps
//   occlusion, roughness and metallic in red, green and blue. A path ending in a channel list
//   says which channel holds which map: `"textures/rock_nrm_rgh.png#roughness=a"`, or
//   `"#occlusion=r,roughness=g,metallic=b"`. The material reads those channels straight from the
//   picture (no copy is made), multiplied by its own roughness and metalness as usual. Without a
//   list, three.js's usual channels apply (roughness green, metalness blue, occlusion red).
//
//   const rock = new THREE.MeshStandardNodeMaterial({ roughness: 1 });
//   setMaps(rock, {
//     map: "textures/rock_alb_ht.png",
//     normalMap: "textures/rock_nrm_rgh.png",
//     roughnessMap: "textures/rock_nrm_rgh.png#roughness=a",
//   });
//
// Written by `z3d new`; `z3d skills update` keeps it in step with z3d.

import * as THREE from "three/webgpu";
import * as TSL from "three/tsl";

export type Channel = "r" | "g" | "b" | "a";

/** Which of a picture's channels hold occlusion, roughness and metallic. */
export interface Packing {
  occlusion?: Channel;
  roughness?: Channel;
  metallic?: Channel;
}

/** Reads `roughness=a` or `occlusion=r,roughness=g,metallic=b`. */
export function parsePacking(text: string): Packing {
  const packing: Packing = {};
  for (const part of text.split(",").map((p) => p.trim()).filter((p) => p)) {
    const [name, channel] = part.split("=").map((p) => p.trim());
    if (channel === undefined) throw new Error(`\`${part}\` should be a map and a channel, such as \`roughness=a\``);
    if (!["r", "g", "b", "a"].includes(channel)) throw new Error(`\`${channel}\` isn't a channel; the channels are r, g, b and a`);
    const key = name === "ao" ? "occlusion" : name;
    if (key !== "occlusion" && key !== "roughness" && key !== "metallic") throw new Error(`\`${name}\` isn't a packed map; the maps are occlusion, roughness and metallic`);
    if (packing[key] !== undefined) throw new Error(`\`${name}\` is given twice`);
    packing[key] = channel as Channel;
  }
  if (Object.keys(packing).length === 0) throw new Error("the channel list is empty; write it like `#roughness=a`");
  return packing;
}

/**
 * Splits a texture path into the picture and its channel list (`"rock.png#roughness=a"`). A `#`
 * part without `=` stays in the path.
 */
export function splitPacked(path: string): { picture: string; packing: Packing | null } {
  const at = path.lastIndexOf("#");
  if (at < 0 || !path.slice(at + 1).includes("=")) return { picture: path, packing: null };
  try {
    return { picture: path.slice(0, at), packing: parsePacking(path.slice(at + 1)) };
  } catch (e) {
    throw new Error(`in the texture path \`${path}\`: ${(e as Error).message}`);
  }
}

const loader = new THREE.TextureLoader();
const loaded = new Map<string, THREE.Texture>();

function load(picture: string, colour: boolean): THREE.Texture {
  const key = `${colour ? "c" : "d"}:${picture}`;
  let texture = loaded.get(key);
  if (!texture) {
    texture = loader.load(picture);
    texture.colorSpace = colour ? THREE.SRGBColorSpace : THREE.NoColorSpace;
    texture.wrapS = texture.wrapT = THREE.RepeatWrapping;
    texture.anisotropy = 8;
    loaded.set(key, texture);
  }
  return texture;
}

/** A colour picture (sRGB), repeating, loaded once per path. */
export function loadColorTexture(path: string): THREE.Texture {
  return load(path, true);
}

/** A data picture (raw numbers: normal, roughness, metalness, occlusion), repeating. */
export function loadDataTexture(path: string): THREE.Texture {
  return load(splitPacked(path).picture, false);
}

/** The maps `setMaps` puts on a material. Roughness, metalness and ambient occlusion take channel lists. */
export interface MaterialMaps {
  map?: string;
  emissiveMap?: string;
  /** A normal map's RGB (OpenGL convention, +Y up, as glTF and z3d use). */
  normalMap?: string;
  roughnessMap?: string;
  metalnessMap?: string;
  aoMap?: string;
}

/** Puts textures on a node material, reading colour as sRGB, data as numbers, and channel lists. */
export function setMaps(material: THREE.MeshStandardNodeMaterial, maps: MaterialMaps): void {
  if (maps.map) material.map = loadColorTexture(maps.map);
  if (maps.emissiveMap) material.emissiveMap = loadColorTexture(maps.emissiveMap);
  if (maps.normalMap) material.normalMap = loadDataTexture(maps.normalMap);
  for (const slot of ["roughnessMap", "metalnessMap", "aoMap"] as const) {
    const path = maps[slot];
    if (!path) continue;
    const { picture, packing } = splitPacked(path);
    const texture = load(picture, false);
    if (!packing) {
      material[slot] = texture;
      continue;
    }
    // Each map the list names, read from its channel (a list can fill all three).
    const sample = TSL.texture(texture);
    if (packing.roughness) material.roughnessNode = sample[packing.roughness].mul(TSL.materialRoughness);
    if (packing.metallic) material.metalnessNode = sample[packing.metallic].mul(TSL.materialMetalness);
    if (packing.occlusion) material.aoNode = sample[packing.occlusion];
  }
}
