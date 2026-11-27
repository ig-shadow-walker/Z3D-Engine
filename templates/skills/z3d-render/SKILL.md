---
name: z3d-render
description: How z3d games look and how fast they run - z3d.toml's [render] (the look: pixel, hd2d, toon, realistic; raytracing), quality levels and platform budgets, every render setting (anti-aliasing, shadows, bloom, ambient occlusion, render scale, outlines), target_fps and vsync, the runtime quality adjustment, RenderPresets for graphics menus, and z3d render and z3d profile. Use for graphics quality, art style, shadows, jaggies, frame rate, slow frames or performance on phones.
---

# Render

Every game has one look, set in z3d.toml's `[render]`, and every platform a budget: the
highest quality level its games use. The look's values for the level in effect turn into
Bevy's camera and light settings on every camera. While the game runs with a window, the
runtime adjustment keeps it at its frame rate by lowering the render scale, then the level.

## Files

- `z3d.toml`: `[render]` (`look`, `budgets`, `level`, `target_fps`, `vsync`, `3d`, any setting) and
  `[render.mobile]`, `[render.handheld]`, `[render.desktop]`, `[render.high]` for one level only.
- Scene files: cameras and lights. Lights keep their own `shadow_maps_enabled`.
- `src/lib.rs`: a graphics menu changing `RenderPresets` (`z3d_engine::render`).

## How it works

- Looks: `pixel` (pixel art: drawn at `pixel.width` by `pixel.height`, scaled up by whole
  pixels, nearest-pixel textures), `hd2d` (smooth 2D, MSAA), `toon` (cel-shaded 3D: every
  `StandardMaterial` drawn in `toon.bands` bands, with outlines) and `realistic` (the default:
  shadows, ambient occlusion, bloom, TAA). The look can't change while running.
- Raytracing: `raytracing = true` in `[render]` adds raytraced lighting on GPUs that can, at
  the desktop and high levels; `z3d new --raytracing` writes it. Off by default. It's a setting
  apart from the look: any look may set it, and the realistic look draws it. Where the look
  (pixel, hd2d, toon) or the GPU can't, the game warns once and draws without it.
- `3d = false` (2D games `z3d new` makes have it): 3D drawing (`StandardMaterial`, 3D lights,
  glTF models, the toon look) isn't built into the game, which makes it about 15% smaller. Only
  the pixel and hd2d looks go with it; a scene using a 3D type then fails `z3d check` saying so.
  Set `3d = true` (or remove the line) to draw 3D things in a 2D game.
- Levels, from cheapest: mobile, handheld, desktop, high. Budgets default to mobile on phones
  and desktop on computers; `budgets = { macos = "high" }` raises one. The level in effect is
  never above the budget.
- Each setting's value comes from layers, each over the one before: the look, the look's
  values for the level, `[render]`, `[render.<level>]`, then changes made while running.
- Point and spot lights: at most `shadows.max_lights` cast shadows at once (1 on mobile, 2 on
  handheld, 4 on desktop, 8 on high); the ones whose range comes nearest the camera keep
  theirs, the rest still light the scene. A shadowed point light draws the scene six times
  (a spot light once), so each costs frame time: raise the number only as far as frames allow.
  `z3d render` shows every setting with its source; settings the game fixed (the last three)
  are marked `*` and the adjustment never touches them.
- The adjustment: every second it compares frame times with `target_fps`. Two slow seconds
  lower `render_scale` by 0.1 (within its `{ min, max }`), then the level; long good stretches
  raise them. It's off without a window, with `target_fps = "max"`, and while z3d controls the
  clock (`z3d pause`, playtests), so pictures repeat. `level = "high"` pins the level; only
  the scale moves then.
- `target_fps`: `"display"` (the screen's rate; phones keep to 60 at the mobile level), `"max"`
  (as fast as it can, quality as set) or a number (a cap; above the screen's only with `vsync = false`).
- `z3d render` lists all 23 settings with what each does; `z3d docs render` and
  `z3d docs presets` list the types.

## Doing common things

1. Pick and tune the look:
   ```toml
   # z3d.toml
   [render]
   look = "realistic"
   budgets = { macos = "high", windows = "high", linux = "high" }
   bloom = 0.3
   shadows = { map_size = 4096, filtering = "soft" }

   [render.mobile]
   shadows = { map_size = 1024, cascades = 1 }
   ambient_occlusion = "off"
   ```
   Then `z3d check`, `z3d render` (sources), `z3d shot` and look at the picture.
2. Try a setting live before writing it down: `z3d render set shadows.map_size 4096`,
   `z3d shot`, compare; `z3d render reset shadows.map_size` drops it. Keep what works by writing
   it in `[render]`.
3. See what a phone gets: `z3d render level mobile`, `z3d shot`; `z3d render level auto` gives the
   level back to the adjustment.
4. Fixed quality and frame rate (a fast PC game, or a benchmark):
   ```toml
   # z3d.toml
   [render]
   look = "toon"
   level = "desktop"
   target_fps = 144
   vsync = false
   outline = { width = 3.0, color = [0.0, 0.0, 0.0] }
   toon = { bands = 4 }
   ```
5. A graphics menu. Changes made in code are runtime changes, like `z3d render set`:
   ```rust
   use z3d_engine::presets::Level;
   use z3d_engine::render::{Adjustment, RenderPresets};

   fn graphics_low(mut presets: ResMut<RenderPresets>, mut adjustment: ResMut<Adjustment>) {
       presets.set_level(Level::Mobile);
       // Keep the adjustment from raising it again.
       adjustment.level_forced = true;
       if let Err(problem) = presets.set("shadows.enabled", "false") {
           warn!("{problem}");
       }
   }
   ```
   `presets.reset("shadows.enabled")` goes back to z3d.toml's value; `presets.settings()` reads them.
6. Find what's slow: start the game with a window (`z3d run --release` for real numbers), play
   to the slow part, set `z3d render set target_fps max` and `z3d render set vsync false` (frames
   that wait for the screen hide how much room there is), then `z3d profile --seconds 10`. It
   says what limits the frame rate: the GPU (render_scale, anti_aliasing, ambient_occlusion,
   shadows.map_size and bloom cost it), the render thread (preparing the drawing: fewer objects,
   fewer shadow-casting lights, `shadows.max_lights`) or the update (the game's own systems and
   physics: render settings won't help). Change one setting at a time and profile again.

## Inspect and check

- `z3d render`: look, level, budget, render scale, whether the adjustment is on (and why not),
  frame time, and every setting with its value and source.
- `z3d render set <setting> <value>` (values as in z3d.toml: `4096`, `taa`, `"{ min = 0.5, max = 1.0 }"`),
  `z3d render reset <setting>`, `z3d render level <level>`.
- `z3d shot` (and `z3d shot --size 1920x1080`) for how it looks; always look at the picture.
- `z3d profile`: frame statistics (average, p50, p95, p99, worst) for the update, physics,
  the render thread and whole frames, and what limits the frame rate. Render pass GPU times
  come on Vulkan and DirectX 12; Macs and iPhones don't report them.
- `z3d shot --from 0,40,-30 --at 0,0,0` takes the picture from anywhere (from that point, looking
  at the other), for an overview.

## Pitfalls

- MSAA (`msaa2`, `msaa4`, `msaa8`; hd2d uses `msaa4`) turns off outlines, ambient occlusion and
  raytraced lighting; the log warns once. Use `fxaa`, `smaa` or `taa` to have them. TAA is 3D
  only: 2D cameras get FXAA instead.
- `bloom` needs `hdr = true`; the pixel, hd2d and toon looks have it off.
- The background colour (the sky where nothing is drawn) is Bevy's `ClearColor` resource:
  `app.insert_resource(ClearColor(Color::srgb(0.02, 0.03, 0.08)))`. `DistanceFog` on the camera
  fades distant things to its colour, lights included: an overview from far away looks unlit.
- The runtime adjustment lowers the render scale only when the GPU is what's slow; when the
  render thread is, it lowers the level; when the game's own update is, it changes nothing
  (`z3d render` says why it last moved).
- No shadows although `shadows.enabled` is true: Bevy's lights default to
  `shadow_maps_enabled: false`. The presets can only turn a light's shadows off, never on.
  A point or spot light also loses its shadows while more than `shadows.max_lights` nearer
  ones have theirs.
- `z3d render level high` fails on a computer whose budget is desktop (the default): add
  `budgets = { macos = "high" }` (or the platform's) first.
- Headless games (the background game z3d's commands start) don't adjust and draw nothing
  between shots, so `z3d profile` there measures only the CPU side. Profile under `z3d run`.
  The game's own code is less optimised without `--release`; profile a release build for
  numbers that match an export.
- Changes made with `z3d render set` live until the game stops. A playtest doesn't reset them.
- A setting written in z3d.toml is fixed: `render_scale = 0.75` stops the adjustment moving the
  scale. Write a range (`render_scale = { min = 0.6, max = 1.0 }`) to keep it adaptive.
- `raytracing = true`: z3d builds raytracing into the game (the `raytraced` feature: a longer
  first build), which it leaves out while the setting is off. Point lights don't take part
  (light it with a `DirectionalLight`, emissive materials and environment maps); skinned meshes
  and meshes with vertex colours cast no raytraced light or shadow. Phones and handhelds draw
  without it unless `[render.handheld]` (or `[render.mobile]`) says `raytracing = true` too.
- `raytracing = true` with the pixel, hd2d or toon look: those looks draw their own way, so
  `z3d render` shows `raytracing false` from "the look", the game warns once, and raytracing
  isn't built in. Switch the look to realistic to have it.
- A game built without raytracing can't turn it on while running (`z3d render set raytracing
  true` changes the setting, not what's built in): write it in z3d.toml, which rebuilds.
- `z3d new --look pixel` or `hd2d` makes a 2D game (a `Camera2d`, 2D physics); changing the
  look of an existing game doesn't change its scenes or physics.
- `render_scale` only applies to 3D looks; the pixel look's size is `pixel.width` and `pixel.height`.
