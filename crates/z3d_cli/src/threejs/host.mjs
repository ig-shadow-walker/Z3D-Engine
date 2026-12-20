// z3d's host for three.js games (written to ~/.z3d/web/ by `z3d setup web`).
//
// It runs the game's Vite development server, opens the game in Chromium (headless for z3d's
// own commands, a window for `z3d run`), and answers z3d's commands over JSON-RPC on
// 127.0.0.1, the same way a Z3D game does, through the bridge the game loads in development
// (src/z3d/bridge.ts). Settings come from the environment:
//   Z3D_GAME_DIR   the game's folder            Z3D_PORT      the port to answer on
//   Z3D_HEADLESS   no window                    Z3D_PAUSED    z3d holds the clock from the start
//   Z3D_SEED       random numbers' seed         Z3D_DATA_DIR  the browser profile (player data)
//   Z3D_WIDTH, Z3D_HEIGHT  the page's size      Z3D_IDLE_EXIT seconds without a request, then quit
//   Z3D_WEBGL      draw with three.js's WebGL2 fallback

import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const env = process.env;
const gameDir = fs.realpathSync(env.Z3D_GAME_DIR ?? process.cwd());
const port = Number(env.Z3D_PORT);
const headless = Boolean(env.Z3D_HEADLESS);
const width = Number(env.Z3D_WIDTH || 1280);
const height = Number(env.Z3D_HEIGHT || 720);
const idleExit = Number(env.Z3D_IDLE_EXIT || 0);
let seed = env.Z3D_SEED !== undefined ? Number(env.Z3D_SEED) : null;
let paused = Boolean(env.Z3D_PAUSED);
let lastRequest = Date.now();
let pageVersion = 0;
let reloading = null;
// A system's sandbox played in place of the game (`z3d open systems/telekinesis`), or none.
let scene = null;

function log(line) {
  process.stderr.write(line + "\n");
}

// The game's own Vite, from its node_modules.
const gameRequire = createRequire(path.join(gameDir, "package.json"));
const vite = await import(pathToFileURL(gameRequire.resolve("vite")).href);
const server = await vite.createServer({
  root: gameDir,
  configFile: fs.existsSync(path.join(gameDir, "vite.config.ts")) ? path.join(gameDir, "vite.config.ts") : undefined,
  logLevel: "warn",
  clearScreen: false,
  server: { host: "127.0.0.1", port: 0, strictPort: false },
});
await server.listen();
const base = server.resolvedUrls?.local?.[0] ?? `http://127.0.0.1:${server.config.server.port}/`;

// WebGPU where this machine's Chromium can; three.js falls back to WebGL2 by itself.
const args = ["--enable-unsafe-webgpu", "--ignore-gpu-blocklist", "--enable-features=Vulkan,WebGPU", "--autoplay-policy=no-user-gesture-required"];
if (!headless) args.push(`--window-size=${width},${height + 90}`);
// Full Chromium (its own headless mode, not the stripped-down headless shell): it draws with
// the GPU and composites WebGPU canvases into pictures, like a window does.
// A window keeps the screen's own pixel ratio; headless pictures are 1:1.
const view = headless ? { viewport: { width, height }, deviceScaleFactor: 1 } : { viewport: null };
let context = null;
let browser = null;
let page = null;

async function openBrowser() {
  if (env.Z3D_DATA_DIR) {
    fs.mkdirSync(env.Z3D_DATA_DIR, { recursive: true });
    context = await chromium.launchPersistentContext(env.Z3D_DATA_DIR, { channel: "chromium", headless, args, ...view });
  } else {
    browser = await chromium.launch({ channel: "chromium", headless, args });
    context = await browser.newContext(view);
  }
  page = context.pages()[0] ?? (await context.newPage());
  page.on("console", (message) => {
    const type = message.type();
    const text = message.text();
    // Failed loads are reported with their address below.
    if (text.startsWith("Failed to load resource")) return;
    if (type === "error" || type === "warning" || type === "log") log(`browser ${type}: ${text}`);
  });
  page.on("response", (response) => {
    if (response.status() >= 400) {
      const file = response.url().replace(base, "");
      log(`browser error: ${file} couldn't load (${response.status()}${response.status() === 404 ? ": no such file; files in public/ load by relative paths, such as models/ship.glb" : ""})`);
    }
  });
  page.on("pageerror", (error) => log(`browser error: ${error.message}`));
  page.on("close", () => shutdown(0));
  if (browser) browser.on("disconnected", () => shutdown(0));
}

function pageUrl() {
  const params = new URLSearchParams();
  if (paused) params.set("z3d-paused", "1");
  if (seed !== null) params.set("z3d-seed", String(seed));
  if (env.Z3D_WEBGL) params.set("z3d-webgl", "1");
  if (scene) params.set("z3d-scene", scene);
  // No window: the game keeps to what gives the same result every time (cloth on the CPU).
  if (headless) params.set("z3d-headless", "1");
  const query = params.toString();
  return base + (query ? "?" + query : "");
}

async function load() {
  await page.goto(pageUrl(), { waitUntil: "load" });
  await page.waitForFunction(() => window.__z3d?.ready === true, null, { timeout: 120000 });
  pageVersion += 1;
}

const NO_NAVIGATION = "the game has no navigation: make it with `await Navigation.create(game)` (from src/z3d/navigation; see the z3d-threejs-navigation skill)";
const NO_PHYSICS = "the game has no physics: make it with `await Physics.create(game)` (from src/z3d/physics; see the z3d-threejs-physics skill)";
const NO_CLOTH = "the game has no cloth: add one with `await Cloth.add(physics, object, { file })` (from src/z3d/cloth; see the z3d-threejs-cloth skill)";
// A `z3d physics` command, answered by the game's physics once the game makes it (src/z3d/physics).
const physics = (name) => async (p) => bridge("command", { name, params: p, missing: NO_PHYSICS });

async function bridge(name, params) {
  if (reloading) await reloading;
  return page.evaluate(([n, p]) => window.__z3d[n](p ?? {}), [name, params ?? {}]);
}

let shots = 0;
const handlers = {
  "z3d.hello": async () => {
    const hello = page ? await page.evaluate(() => window.__z3d?.hello?.() ?? null).catch(() => null) : null;
    return { pid: process.pid, dir: gameDir, engine: "threejs", url: base, headless, backend: hello?.backend ?? null };
  },
  "z3d.quit": async () => {
    setTimeout(() => shutdown(0), 50);
    return { quitting: true };
  },
  "z3d.clock": async (p) => {
    if (p?.action === "pause" || p?.action === "step") paused = true;
    if (p?.action === "resume") paused = false;
    return bridge("clock", p);
  },
  "z3d.seed": async (p) => {
    seed = Number(p?.seed ?? 0);
    return bridge("seed", p);
  },
  "z3d.input": async (p) => bridge("input", p),
  "z3d.actions_set": async (p) => bridge("actionsSet", p),
  "z3d.world": async () => bridge("world"),
  "z3d.audio": async () => bridge("audio"),
  "z3d.set_live": async (p) => bridge("setLive", p),
  "z3d.click": async (p) => bridge("click", p),
  // Navigation answers these once the game makes it (src/z3d/navigation).
  "z3d.nav": async (p) => bridge("command", { name: "nav", params: p, missing: NO_NAVIGATION }),
  "z3d.nav_set": async (p) => bridge("command", { name: "nav_set", params: p, missing: NO_NAVIGATION }),
  // `z3d physics` on its own says so when there's none, rather than failing.
  "z3d.physics": async (p) => {
    try {
      return await bridge("command", { name: "physics", params: p, missing: NO_PHYSICS });
    } catch (error) {
      if (!String(error?.message ?? error).includes(NO_PHYSICS)) throw error;
      return { engine: null, message: `T${NO_PHYSICS.slice(1)}.` };
    }
  },
  "z3d.physics_ray": physics("physics_ray"),
  "z3d.physics_cast": physics("physics_cast"),
  "z3d.physics_overlaps": physics("physics_overlaps"),
  "z3d.physics_touching": physics("physics_touching"),
  "z3d.physics_push": physics("physics_push"),
  "z3d.physics_gravity": physics("physics_gravity"),
  "z3d.physics_events": physics("physics_events"),
  "z3d.physics_outlines": physics("physics_outlines"),
  // Cloth answers these once the game has one (src/z3d/cloth); before that the bridge
  // reads cloth files and has the wind.
  "z3d.cloth": async (p) => bridge("command", { name: "cloth", params: p, missing: NO_CLOTH }),
  "z3d.cloth_set": async (p) => bridge("command", { name: "cloth_set", params: p, missing: NO_CLOTH }),
  "z3d.cloth_check": async (p) => bridge("command", { name: "cloth_check", params: p, missing: NO_CLOTH }),
  "z3d.profile": async (p) => ({ ...(await bridge("profile", p)), headless }),
  "z3d.shot": async (p) => {
    if (reloading) await reloading;
    const size = page.viewportSize();
    const w = Number(p?.width ?? 0) || size?.width || width;
    const h = Number(p?.height ?? 0) || size?.height || height;
    const resize = headless && (!size || size.width !== w || size.height !== h);
    if (resize) await page.setViewportSize({ width: w, height: h });
    // The game's loop holds off while z3d draws the picture (from a viewpoint of its own with
    // --from) and the screenshot is taken.
    await bridge("hold", { on: true });
    try {
      const frame = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(null)))));
      // The first frame at a new size can come out empty (effects that read the frame's depth
      // are a frame behind the new size): draw one to settle it, then the picture.
      if (resize) {
        await bridge("draw", { from: p?.from ?? null, at: p?.at ?? null });
        await frame();
      }
      await bridge("draw", { from: p?.from ?? null, at: p?.at ?? null });
      await frame();
      fs.mkdirSync(path.dirname(p.path), { recursive: true });
      await page.screenshot({ path: p.path, type: "png" });
    } finally {
      await bridge("hold", { on: false });
    }
    if (resize && size) {
      await page.setViewportSize(size);
      await bridge("draw");
    }
    shots += 1;
    return { id: shots, width: w, height: h };
  },
  "z3d.shot_status": async () => ({ done: true }),
  "z3d.scene_status": async () => ({ files: { [scene ?? "index.html"]: { version: pageVersion } }, loading_animators: 0 }),
  "z3d.open_scene": async (p) => {
    // A sandbox's folder under src/game (`systems/telekinesis`), or none for the game itself.
    const want = typeof p?.scene === "string" && p.scene ? p.scene.replace(/^src\/game\//, "").replace(/\/sandbox\.ts$/, "").replace(/\/$/, "") : null;
    const changed = want !== scene;
    scene = want;
    if (changed) {
      reloading = load().finally(() => {
        reloading = null;
      });
      await reloading;
    }
    return { scene: scene ?? "index.html", changed, start_scene: "index.html" };
  },
  "z3d.reload": async () => {
    // Afresh from the files, with z3d holding the clock: a playtest's start.
    paused = true;
    reloading = load().finally(() => {
      reloading = null;
    });
    return { reloaded: [scene ?? "index.html"] };
  },
};

function shutdown(code) {
  Promise.resolve()
    .then(() => context?.close())
    .catch(() => {})
    .then(() => browser?.close())
    .catch(() => {})
    .then(() => server.close())
    .catch(() => {})
    .finally(() => process.exit(code));
}

const rpc = http.createServer((request, response) => {
  let body = "";
  request.on("data", (chunk) => (body += chunk));
  request.on("end", async () => {
    lastRequest = Date.now();
    let id = null;
    let reply;
    try {
      const call = JSON.parse(body);
      id = call.id ?? null;
      const handler = handlers[call.method];
      if (!handler) {
        throw new Error(`\`${call.method}\` isn't available in three.js games (z3d's three.js support covers pictures, queries, the clock, input, playtests and profiling)`);
      }
      reply = { jsonrpc: "2.0", id, result: await handler(call.params ?? {}) };
    } catch (error) {
      const message = String(error?.message ?? error).replace(/^page\.evaluate: (Error: )?/, "").split("\n")[0];
      reply = { jsonrpc: "2.0", id, error: { code: -1, message } };
    }
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(reply));
  });
});
// z3d's commands reach the game from now on; the ones that need the page wait for it.
reloading = (async () => {
  await openBrowser();
  await load();
})().finally(() => {
  reloading = null;
});
await new Promise((resolve, reject) => rpc.listen(port, "127.0.0.1", resolve).on("error", reject));
try {
  await reloading;
} catch (error) {
  log(`z3d: the game couldn't start in Chromium: ${error?.message ?? error}`);
  shutdown(1);
}
log(`z3d: ${base} is running in Chromium${headless ? " (headless)" : ""}`);

if (idleExit > 0) {
  setInterval(() => {
    if (Date.now() - lastRequest > idleExit * 1000) shutdown(0);
  }, 5000).unref();
}
process.on("SIGTERM", () => shutdown(0));
process.on("SIGINT", () => shutdown(0));
