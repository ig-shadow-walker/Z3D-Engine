// z3d's runtime for three.js games: the game. It owns the renderer (WebGPU where the browser
// has it, WebGL2 otherwise: one `WebGPURenderer`, shaders in TSL work on both), the scene and
// camera, the clock, input and random numbers, and runs the game's systems once a tick.
//
//   const game = await Game.create(canvas, { input: { move: ["WASD", "gamepad:LeftStick"] } });
//   game.each((time) => { ... });   // every tick, in the order added
//   game.late((time) => { ... });   // every tick, after all of those (poses are final)
//   game.start();
//
// Characters dressed on the Zetta 3D platform wear their outfits on their own: a model whose GLB
// carries an outfit config (`z3d zetta import` puts it in, as `zettaOutfit` in the scene's
// extras) has its garments' cloth moved by Zetta's own solver from the tick after it's added to
// the scene, with no call from the game (see outfit/index.ts; that code is only downloaded by
// games with such a model). `{ outfits: false }` in the options turns this off for the game, and
// `model.userData.Outfit = { enabled: false }` before adding it for one model. `skinContact` in the
// options says how closely their cloth meets the skin (see outfit/index.ts).
//
// While the game is developed, z3d's bridge (bridge.ts, left out of `z3d build --target web`)
// lets z3d's commands drive it: pictures, queries, pausing and stepping, presses, playtests.

import * as THREE from "three/webgpu";
import { Clock, type Time } from "./clock";
import { Input, type Bindings } from "./input";
import { Random } from "./random";
import { Shake, ShakeOn } from "./feel";
import { component } from "./world";
import type { SkinContact } from "./outfit/runtime";

export type System = (time: Time) => void;

export interface GameOptions {
  // The actions and their bindings (see input.ts).
  input: Bindings;
  // Random numbers start from this (none: different every run). Playtests set their own.
  seed?: number;
  // The colour where nothing is drawn.
  background?: THREE.ColorRepresentation;
  // Models carrying a Zetta 3D outfit wear it on their own (default true; see above).
  outfits?: boolean;
  // How closely their cloth meets the skin: "automatic" (the default), "full", "light" or "off".
  skinContact?: SkinContact;
}

// Models with an outfit config in them (`userData.zettaOutfit`, from the GLB's scene extras)
// added to anything since the last tick. Each game takes those now in its scene.
const OUTFIT_KEY = "zettaOutfit";
const dressed = new Set<THREE.Object3D>();
const wearing = new WeakSet<THREE.Object3D>();
let watching = false;

// Notes every model with an outfit config added anywhere (`add`, and `attach`, which adds).
// Looking costs one property read per added node; nothing else changes about adding.
function watchForOutfits(): void {
  if (watching) return;
  watching = true;
  const add = THREE.Object3D.prototype.add;
  THREE.Object3D.prototype.add = function (this: THREE.Object3D, ...objects: THREE.Object3D[]) {
    const result = add.apply(this, objects);
    for (const object of objects) {
      if (!object?.isObject3D) continue;
      object.traverse((node) => {
        const raw = node.userData?.[OUTFIT_KEY];
        if (raw && typeof raw === "object") dressed.add(node);
      });
    }
    return result;
  } as typeof add;
}

// The scene `node` is in, if any.
function sceneOf(node: THREE.Object3D): THREE.Object3D | null {
  let at: THREE.Object3D | null = node;
  while (at) {
    if ((at as THREE.Scene).isScene) return at;
    at = at.parent;
  }
  return null;
}

// Whether `node` or a node above it says not to wear its outfit (`userData.Outfit.enabled` false).
function outfitRefused(node: THREE.Object3D): boolean {
  for (let at: THREE.Object3D | null = node; at; at = at.parent) {
    const outfit = at.userData?.Outfit as { enabled?: unknown } | undefined;
    if (outfit && outfit.enabled === false) return true;
  }
  return false;
}

// Frame times kept for `z3d profile`.
export class FrameStats {
  frames: number[] = [];
  updates: number[] = [];
  draws: number[] = [];
  since = performance.now();

  reset(): void {
    this.frames = [];
    this.updates = [];
    this.draws = [];
    this.since = performance.now();
  }

  add(list: number[], ms: number): void {
    list.push(ms);
    if (list.length > 3600) list.shift();
  }
}

export class Game {
  readonly renderer: THREE.WebGPURenderer;
  readonly scene = new THREE.Scene();
  readonly camera: THREE.PerspectiveCamera;
  readonly clock = new Clock();
  readonly time: Time = this.clock;
  readonly random: Random;
  readonly input: Input;
  // The camera's shake: `game.shake.add(0.5)` on a hit.
  readonly shake = new Shake();
  readonly stats = new FrameStats();
  // "webgpu" or "webgl2", once started.
  backend: "webgpu" | "webgl2" = "webgl2";
  // Frames drawn.
  frame = 0;
  // The last drawn frame's draw calls and triangles, post-processing included (`z3d profile`
  // reports them).
  drawCalls = 0;
  triangles = 0;
  // Post-processing (bloom, a shockwave, colour grading): when set, frames are drawn through
  // it instead of straight to the screen. Build it on `game.renderer`, `game.scene` and
  // `game.camera` (see the z3d-threejs-render skill).
  pipeline: THREE.RenderPipeline | null = null;
  // Set by z3d while it takes a picture: the loop doesn't draw over it.
  holdDrawing = false;
  // z3d commands parts of the runtime answer while the game is developed, by name
  // (navigation's `nav` and `nav_set`): the bridge passes them on.
  readonly commands = new Map<string, (params: Record<string, unknown>) => unknown>();
  // What z3d waits for after each step it takes the game through itself (`z3d step`, a
  // playtest's `wait`): work that comes back a frame or two later in play (cloth simulated
  // on the graphics card).
  readonly settlers: (() => Promise<void>)[] = [];
  private readonly systems: System[] = [];
  private readonly lateSystems: System[] = [];
  private readonly wearsOutfits: boolean;
  // How closely outfits' cloth meets the skin, where a model doesn't say (outfit/index.ts).
  readonly skinContact: SkinContact;
  private readonly drawers: ((camera: THREE.PerspectiveCamera) => void)[] = [];
  private readonly shakeOn = new ShakeOn();
  private lastFrame = 0;
  private running = false;

  private constructor(readonly canvas: HTMLCanvasElement, options: GameOptions) {
    const params = new URLSearchParams(location.search);
    const seed = params.get("z3d-seed");
    this.random = new Random(seed !== null ? Number(seed) : (options.seed ?? Math.floor(Math.random() * 2 ** 32)));
    this.clock.controlled = params.has("z3d-paused");
    this.input = new Input(options.input);
    this.wearsOutfits = options.outfits ?? true;
    this.skinContact = options.skinContact ?? "automatic";
    if (this.wearsOutfits) watchForOutfits();
    // `[web] renderer = "webgl2"` in z3d.toml draws with the WebGL2 fallback while developing,
    // to check the game on browsers without WebGPU.
    this.renderer = new THREE.WebGPURenderer({ canvas, antialias: true, forceWebGL: params.has("z3d-webgl") });
    this.renderer.shadowMap.enabled = true;
    // Counted per drawn frame (see draw()), not per render pass.
    this.renderer.info.autoReset = false;
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.scene.background = new THREE.Color(options.background ?? 0x15171e);
    this.camera = new THREE.PerspectiveCamera(50, 1, 0.1, 500);
    this.camera.name = "Camera";
    this.scene.add(this.camera);
    component(this.camera, "Shake", this.shake);
  }

  // Makes the game and its renderer (async: the GPU is asked for first).
  static async create(canvas: HTMLCanvasElement, options: GameOptions): Promise<Game> {
    const game = new Game(canvas, options);
    try {
      await game.renderer.init();
    } catch (error) {
      // Neither WebGPU nor WebGL2: say so instead of a blank page.
      showUnsupported(canvas);
      throw error;
    }
    const backend = (game.renderer.backend as { isWebGPUBackend?: boolean }).isWebGPUBackend;
    game.backend = backend ? "webgpu" : "webgl2";
    game.resize();
    addEventListener("resize", () => game.resize());
    return game;
  }

  // Runs `system` every tick, after the ones added before it.
  each(system: System): void {
    this.systems.push(system);
  }

  // Runs `system` every tick after all the `each` systems, in the order added: for work that
  // needs the tick's final poses, whatever order the game's own systems were added in (an
  // outfit's cloth steps here, after the game's animation mixers have updated).
  late(system: System): void {
    this.lateSystems.push(system);
  }

  // One tick of the game: input, then every system, then the late ones, then feel.
  tick(realSeconds: number): void {
    const started = performance.now();
    this.input.update();
    this.clock.advance(realSeconds);
    for (const system of this.systems) system(this.time);
    if (dressed.size && this.wearsOutfits) this.dress();
    for (const system of this.lateSystems) system(this.time);
    this.shake.settle(this.clock.feelDelta);
    this.input.afterTick();
    this.stats.add(this.stats.updates, performance.now() - started);
  }

  // Wears the outfits of models added to this game's scene since the last tick, posed as this
  // tick's systems left them. One the game wears itself (`wearOutfit`) is left alone.
  private dress(): void {
    for (const node of [...dressed]) {
      const scene = sceneOf(node);
      if (scene && scene !== this.scene) continue; // another game's
      // Not in a scene yet: found again when what holds it is added.
      dressed.delete(node);
      if (!scene || wearing.has(node) || node.userData.Outfit?.file !== undefined || outfitRefused(node)) continue;
      wearing.add(node);
      void import("./outfit")
        .then((outfits) => outfits.wearOutfit(this, node))
        .catch((error) => console.error(`z3d: ${node.name || "a model"} couldn't wear its outfit:`, error));
    }
  }

  // Runs `drawer` before every picture, with the camera as it draws (shaken, or moved for a
  // `z3d shot --from` picture): for effects built to face the camera (bolts, sparks).
  beforeDraw(drawer: (camera: THREE.PerspectiveCamera) => void): void {
    this.drawers.push(drawer);
  }

  // Draws the current state (with the camera's shake on for the picture only).
  draw(): void {
    const started = performance.now();
    this.renderer.info.reset();
    this.shakeOn.apply(this.camera, this.shake, this.clock.feelElapsed);
    for (const drawer of this.drawers) drawer(this.camera);
    if (this.pipeline) this.pipeline.render();
    else this.renderer.render(this.scene, this.camera);
    this.shakeOn.remove(this.camera);
    this.drawCalls = this.renderer.info.render.drawCalls;
    this.triangles = this.renderer.info.render.triangles;
    this.frame += 1;
    this.stats.add(this.stats.draws, performance.now() - started);
  }

  resize(): void {
    const width = this.canvas.clientWidth || innerWidth;
    const height = this.canvas.clientHeight || innerHeight;
    this.renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
    this.renderer.setSize(width, height, false);
    this.camera.aspect = width / Math.max(height, 1);
    this.camera.updateProjectionMatrix();
  }

  // Starts the loop: a tick and a picture every frame (only pictures while z3d holds the
  // clock: it steps the game itself).
  start(): void {
    if (this.running) return;
    this.running = true;
    this.lastFrame = performance.now();
    const frame = (now: number) => {
      const seconds = (now - this.lastFrame) / 1000;
      this.stats.add(this.stats.frames, now - this.lastFrame);
      this.lastFrame = now;
      if (!this.clock.controlled) this.tick(seconds);
      if (!this.holdDrawing) this.draw();
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
    if (import.meta.env.DEV) {
      void import("./bridge").then((bridge) => bridge.install(this));
    }
  }
}

// What players see on a browser (or computer) that offers neither WebGPU nor WebGL2.
function showUnsupported(canvas: HTMLCanvasElement): void {
  const note = document.createElement("div");
  note.setAttribute("data-z3d", "Unsupported");
  note.style.cssText = "position:fixed;inset:0;display:flex;align-items:center;justify-content:center;padding:24px;text-align:center;font:16px/1.5 system-ui,sans-serif;color:#f2f4f8;background:#101218";
  note.textContent = "This game needs WebGPU or WebGL2, which this browser isn't offering. Try a recent Chrome, Edge, Firefox or Safari, with hardware acceleration turned on in its settings.";
  canvas.style.display = "none";
  document.body.appendChild(note);
}
