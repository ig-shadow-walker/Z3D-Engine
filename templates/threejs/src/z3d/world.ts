// z3d's runtime for three.js games: the world as z3d's tools see it.
//
// Every object in the scene is an entity, found by its address: the names from the scene down
// (`Arena/Player`; an unnamed object, or one sharing its name with a sibling, is its position
// from 0). Its components, which `z3d query`, `z3d describe` and playtests read:
// - `Transform` (translation, rotation, scale), `Visibility` (Visible or Hidden), and its
//   three.js type (`Mesh`, `PerspectiveCamera`, `DirectionalLight`...) with a few values;
// - the game's own: data in `userData` under a capitalised name, set with `component()`.
// `state()` adds game state that isn't in the scene (the score, the phase) as an entity of
// its own, and HTML elements marked `data-z3d="Name"` are entities with `Text` and
// `Element` components (and `z3d click` presses them).

import * as THREE from "three/webgpu";

// Gives `object` a component: `component(player, "Health", { current: 3, max: 3 })`. The value
// stays the object's own (change it in place); z3d reads it as it is.
export function component<T extends object>(object: THREE.Object3D, name: string, value: T): T {
  if (!/^[A-Z]/.test(name)) {
    throw new Error(`component names start with a capital letter (${name})`);
  }
  object.userData[name] = value;
  return value;
}

// The object's component `name`, if it has one.
export function get<T extends object>(object: THREE.Object3D, name: string): T | undefined {
  return object.userData[name] as T | undefined;
}

// Adds tags (`tag:enemy` in queries).
export function tag(object: THREE.Object3D, ...tags: string[]): void {
  const list: string[] = (object.userData.tags ??= []);
  for (const t of tags) {
    if (!list.includes(t)) list.push(t);
  }
}

const states = new Map<string, object>();

// Game state outside the scene, as an entity named `name` with one component of that name:
// `const game = state("Game", { phase: "playing", score: 0 })`. Change it in place.
export function state<T extends object>(name: string, value: T): T {
  states.set(name, value);
  return value;
}

export interface EntitySnapshot {
  id: string;
  address: string;
  name: string | null;
  parent: string | null;
  children: string[];
  tags: string[];
  components: Record<string, unknown>;
}

// Plain data: numbers, text, lists and objects (three.js vectors and colours included).
function plain(value: unknown, depth = 0): unknown {
  if (value === null || typeof value === "number" || typeof value === "string" || typeof value === "boolean") {
    return value;
  }
  if (depth > 6 || typeof value === "function" || value === undefined) return undefined;
  if (value instanceof THREE.Color) return "#" + value.getHexString();
  if (value instanceof THREE.Object3D) return value.name || `object ${value.id}`;
  // A long list of numbers (a collider's points, a heightfield's heights) as what it is and its length.
  if (ArrayBuffer.isView(value)) return `${value.constructor.name}(${(value as unknown as ArrayLike<number>).length})`;
  if (Array.isArray(value)) return value.map((v) => plain(v, depth + 1));
  if (typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [key, v] of Object.entries(value as Record<string, unknown>)) {
      if (key.startsWith("_") || key.startsWith("is")) continue;
      const p = plain(v, depth + 1);
      if (p !== undefined) out[key] = p;
    }
    return out;
  }
  return undefined;
}

function xyz(v: THREE.Vector3) {
  return { x: v.x, y: v.y, z: v.z };
}

function builtIn(object: THREE.Object3D): Record<string, unknown> {
  const own: Record<string, unknown> = {};
  if (object instanceof THREE.Mesh) {
    const material = Array.isArray(object.material) ? object.material[0] : object.material;
    own.geometry = object.geometry?.type;
    own.material = material?.type;
    own.cast_shadow = object.castShadow;
  } else if (object instanceof THREE.Light) {
    own.intensity = object.intensity;
    own.color = "#" + object.color.getHexString();
    own.cast_shadow = object.castShadow;
  } else if (object instanceof THREE.PerspectiveCamera) {
    own.fov = object.fov;
    own.near = object.near;
    own.far = object.far;
  }
  return own;
}

// An object's address under `root` (the scene): `Arena/Player`.
export function addressOf(object: THREE.Object3D, root: THREE.Object3D): string {
  const parts: string[] = [];
  let at: THREE.Object3D | null = object;
  while (at && at !== root) {
    const parent: THREE.Object3D | null = at.parent;
    const siblings = parent ? parent.children : [at];
    const sameName = at.name ? siblings.filter((s) => s.name === at!.name).length : 0;
    parts.unshift(at.name && sameName === 1 ? at.name : String(siblings.indexOf(at)));
    at = parent;
  }
  return parts.join("/");
}

function elements(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>("[data-z3d]"));
}

// Every entity: the scene's objects, a camera outside the scene, the game's state, and the
// HTML elements marked `data-z3d`.
export function snapshot(scene: THREE.Scene, camera?: THREE.Camera): EntitySnapshot[] {
  const out: EntitySnapshot[] = [];
  const visit = (object: THREE.Object3D, root: THREE.Object3D, prefix: string) => {
    const address = prefix + addressOf(object, root);
    const components: Record<string, unknown> = {
      Transform: {
        translation: xyz(object.position),
        rotation: { x: object.quaternion.x, y: object.quaternion.y, z: object.quaternion.z, w: object.quaternion.w },
        scale: xyz(object.scale),
      },
      Visibility: object.visible ? "Visible" : "Hidden",
      [object.type]: builtIn(object),
    };
    for (const [key, value] of Object.entries(object.userData)) {
      if (/^[A-Z]/.test(key)) components[key] = plain(value) ?? {};
    }
    const tags = Array.isArray(object.userData.tags) ? (object.userData.tags as string[]) : [];
    out.push({
      id: String(object.id),
      address,
      name: object.name || null,
      parent: object.parent && object.parent !== root ? prefix + addressOf(object.parent, root) : null,
      children: object.children.map((c) => prefix + addressOf(c, root)),
      tags,
      components,
    });
    for (const child of object.children) visit(child, root, prefix);
  };
  for (const child of scene.children) visit(child, scene, "");
  if (camera && !camera.parent) {
    const root = new THREE.Object3D();
    const name = camera.name || "Camera";
    const before = camera.name;
    camera.name = name;
    visit(camera, root, "");
    camera.name = before;
    out[out.length - 1].address = name;
  }
  for (const [name, value] of states) {
    out.push({ id: `state:${name}`, address: name, name, parent: null, children: [], tags: [], components: { [name]: plain(value) ?? {} } });
  }
  for (const element of elements()) {
    const name = element.dataset.z3d!;
    const shown = element.offsetParent !== null || getComputedStyle(element).position === "fixed";
    out.push({
      id: `element:${name}`,
      address: name,
      name,
      parent: null,
      children: [],
      tags: [],
      components: {
        Text: { 0: (element.textContent ?? "").trim() },
        Element: { tag: element.tagName.toLowerCase(), visible: shown && getComputedStyle(element).visibility !== "hidden", disabled: (element as HTMLButtonElement).disabled === true },
      },
    });
  }
  return out;
}

// The object at `address`, the game's state named so, or an element marked `data-z3d`.
export function find(scene: THREE.Scene, camera: THREE.Camera | undefined, address: string): THREE.Object3D | object | HTMLElement | undefined {
  if (states.has(address)) return states.get(address);
  const element = elements().find((e) => e.dataset.z3d === address);
  if (element) return element;
  if (camera && !camera.parent && (camera.name || "Camera") === address) return camera;
  let found: THREE.Object3D | undefined;
  scene.traverse((object) => {
    if (!found && object !== scene && addressOf(object, scene) === address) found = object;
  });
  if (found) return found;
  // A short form: the end of one object's address (`Player` for `Arena/Player`).
  const matches: THREE.Object3D[] = [];
  scene.traverse((object) => {
    if (object !== scene && (addressOf(object, scene) + "/").endsWith("/" + address + "/")) matches.push(object);
  });
  return matches.length === 1 ? matches[0] : undefined;
}
