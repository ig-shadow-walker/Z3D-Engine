# Spellbook pack: handoff

This is the state of the spellbook pack and how to work on it. The pack is a port of
[threejs-vfx](https://github.com/majidmanzarpour/threejs-vfx) (MIT; 100 spell effects in 15 schools)
for two engines at once:

- the native Z3D engine (Rust, Bevy 0.20, WGSL/WESL shaders)
- three.js games (TypeScript, WebGPURenderer only)

It lives in `packs/spellbook/`. Nothing in it is committed yet.

State on 2026-12-10:

- **All 100 spells are done.** Each is ported in both engines and checked in pictures against the
  reference, and all 100 cast cleanly in both engines (section 3).
- **All shared modules are done,** including Portal, Mirror, LightShaft and LensFlare.
- **The skills' differences sections are written,** and the pack check, tests and tsc pass.
- **Still open:** the issues in 2e. Sections 2b and 2c keep the per-spell notes from the port.

The appendices hold the porting rules, the notes on every finished module, and the picture
scripts. Read Appendix A before writing any code.

---

## 1. How the pack is built

- **One shader file per shader, run by both engines.** Shaders are `.wesl` files. You edit them
  in the native crate (`packs/spellbook/z3d/crate/src/<dir>/<name>.wesl`). An identical copy lives
  at the same path under `packs/spellbook/threejs/src/`. The three.js side loads it through
  `threejs/src/wesl.ts`, which turns it into a node material.
  - A test checks that every copy is identical: `cargo test -p z3d_pack_spellbook --test copies`.
  - To copy after an edit: `cp z3d/crate/src/<f>.wesl threejs/src/<f>.wesl`, run from `packs/spellbook`.
- **Native half:** `packs/spellbook/z3d/crate/`, a Rust crate named `z3d_pack_spellbook`.
  - `runtime.rs`: the `Ability` trait, `CastCtx`, `Fx`.
  - `abilities/<school>/<id>.rs`: one file per spell.
  - `materials/<name>.rs`: a spell's own shaders.
  - `vfx/<name>.rs`: shared building blocks such as GroundField, Tube and Shell.
  - `effects/`: bursts, decals, fissures.
  - `settings/<id>.rs`: generated from the spell files.
- **three.js half:** `packs/spellbook/threejs/src/`, with the same layout. `index.ts` is the
  public `Spellbook` API and `ability.ts` the base class. A spell is found by file name: there is
  no registry.
- **Spell files:** `packs/spellbook/z3d/assets/spells/<id>.spell.toml`. They hold each spell's
  settings, with the reference's names. There's a copy on the three.js side, and the copies test
  checks those too. Don't change them.
- **Stubs:** every spell, material and module already has a stub file in both crates, wired into
  `mod.rs`. Replace the stub's contents and don't add `mod` lines.
- **Engine support:** the pack draws through the engine's `z3d_engine::vfx`.
  - `ShapeDesc` options: `depth_write`, `depth_always`, `reads_depth`, `shadows`, `double_sided`, `depth_bias`.
  - Blend modes: Add, Premultiplied, Blend, Opaque, Refract.
  - Shader helpers: `scene_color`, `env_reflect`, the `lit::shade` path.
  - These engine changes are uncommitted too. See section 6.
- **Brightness:** both engines match. `GLOW_GAIN = 5.0` is set in `shaders/common.wesl`, and
  three.js divides it back out. Don't add gain factors in spells. The reference looks a little
  brighter and softer because it adds bloom.
- **Randomness:** the reference's `Math.random()` becomes the cast's own random numbers:
  `fx.rand()` natively, `rand()` from `random.ts` in three.js. That way a seed repeats a cast.

## 2. What's left

### 2a. Shared modules

| Module | Reference | State | Used by |
|---|---|---|---|
| Portal | `src/vfx/Portal.js` (682 lines) | **Done (2026-12-09).** Every option, default, update key and method checked against the reference in both engines; seen in pictures through voidrift. See Appendix B. | voidrift, astralgate |
| Mirror | `src/vfx/Mirror.js` (938) | **Done (2026-12-09)**, reflecting the stand-in sky only (no second scene pass). See Appendix B. | blackice, refractcascade |
| LightShaft | `src/vfx/LightShaft.js` (1029) | **Done (2026-12-09).** Every mode, option and method; LINE seen in pictures through godspear. See Appendix B. | godspear |
| LensFlare | `src/vfx/LensFlare.js` (995) | **Done (2026-12-10).** Every option and method; seen in pictures through solarlens. See Appendix B. | solarlens |

Port every mode and option of a module, not only the ones its spells use. Use the reference's
public API:

- **three.js:** the same classes, options and methods.
- **native:** snake_case methods on a struct that the spell owns, made in `new(fx)`.

When a module is finished, add a "how to use" section for it to Appendix B, or to wherever you
keep these notes.

**Mirror** renders the scene a second time for its reflection. Neither engine has a second scene
pass inside a shape, so pick the closest faithful option in each engine and write down what
differs:

- a screen-space reflection that reads the frame with `scene_color(uv)` and blend Refract
- `env_reflect`

### 2b. Spells drafted, not checked (12)

Note (2026-12-09): Appendix B already records hail, sunspear, splatterbrand and meteor as
compared with the reference in pictures in both engines, so in practice 8 drafts were left.

Each of these has full Rust and TypeScript files, plus its material where it has one. They were
written by builders that were stopped part-way. They compile and pass tsc, but nobody has
compared them with the reference. For each one:

1. Read the draft against the reference file line by line.
2. Finish anything missing.
3. Check it in pictures in both engines (section 4).

| Spell | School | Reference | Own material (both engines unless noted) | Modules | Notes |
|---|---|---|---|---|---|
| rime | frost | `abilities/frost/RimeAbility.js` | `sheet_ice` | GroundField, GrowthField, ShatterField | **Done (2026-12-09):** faithful; native plate triangles reordered (underside, edge, top) to stop stripes in curled plates. Pictures match in both engines. |
| bloomburst | verdant | `abilities/verdant/BloomburstAbility.js` | `petal` | GrowthField, VolumeHull | **Done (2026-12-09):** faithful; native field now sorts from the circle centre. Pictures match (differences in 2f). |
| magma | flame | `abilities/flame/MagmaAbility.js` | `magma_blob` | Distortion, LiquidSurface, Projectile | **Done (2026-12-09):** code matched unchanged; pictures match in both engines except the native heat haze (2f). |
| geyser | tide | `abilities/tide/GeyserAbility.js` | `geyser_drop` | LiquidSurface, Projectile, Tube | **Done (2026-12-09):** code matched unchanged; pictures match in both engines. |
| brinelock | tide | `abilities/tide/BrinelockAbility.js` | `brine_ice` | GrowthField, LiquidSurface | **Done (2026-12-09):** faithful; brine_ice gained the missing `fx` import and the growth Spellbreak disruption (off by default). Pictures match in both engines. |
| hail | frost | `abilities/frost/HailAbility.js` | `hail` | GroundField, Projectile | |
| sunspear | flame | `abilities/flame/SunspearAbility.js` | `sunspear` | Distortion, FilamentPaths, Projectile, Shell | |
| splatterbrand | ink | `abilities/ink/SplatterbrandAbility.js` | none | InkDiffusion, Projectile | |
| meteor | flame | `abilities/MeteorAbility.js` (not in a school folder) | `meteor`, `volumetric_fire` | RibbonGeometry | `volumetric_fire` uses `depth_always`. In three.js, `FissureSystem.spawn` needs `settings.meteor` loaded. |
| origami | ink | `abilities/ink/OrigamiAbility.js` | none | FoldMesh, Swarm | **Done (2026-12-09):** faithful; pictures match, native and three.js nearly pixel-identical. |
| scrollward | ink | `abilities/ink/ScrollwardAbility.js` | none | FoldMesh | **Done (2026-12-09):** faithful; pictures match. |
| voidrift | void | `abilities/void/VoidriftAbility.js` | none | Distortion, Portal | **Done (2026-12-09):** code matched the reference unchanged; pictures match in three.js, native differs only by the Refract limit (see 2f). |

Status (2026-12-10): all 12 drafts are checked and done, all 19 spells below are ported and
checked in pictures, and all four shared modules are done. All 100 spells are ported.

### 2c. Spells not started (19)

All are stubs. Some have a material that's partly written:

- **astralgate:** `astral_stone.rs` and `.wesl` exist natively, but there's no three.js `astral_stone.ts` yet.
- **Not written in either engine:** the materials marked as stubs below. Their native files are 1-line stubs.

| Spell | School | Reference | Own material | Modules |
|---|---|---|---|---|
| astralgate | arcane | `abilities/arcane/AstralgateAbility.js` | `astral_stone` | Distortion, GrowthField, Portal | **Done (2026-12-09)**, pictures match except the native lens (2f). |
| arcanevolley | arcane | `abilities/arcane/ArcaneVolleyAbility.js` | `volley` | bursts, decals | **Done (2026-12-09)**, pictures match. |
| prismlance | arcane | `abilities/arcane/PrismLanceAbility.js` | `prism`, `prism_fan` | ShatterField, Tube | **Done (2026-12-09)**, pictures match (the reference's white blaze after the crack is its bloom). |
| runeseal | arcane | `abilities/arcane/RunesealAbility.js` | none | GroundField, Shell, Tube | **Done (2026-12-09)**, pictures match. |
| sanguinepact | blood | `abilities/blood/SanguinePactAbility.js` | `bead_orbit` | FilamentPaths, GroundField, VolumeHull | **Done (2026-12-09)**, pictures match. |
| blackice | frost | `abilities/frost/BlackIceAbility.js` | none | GroundField, Mirror | **Done (2026-12-09)**, pictures match (sheet a touch greyer at grazing angles). |
| sealscript | ink | `abilities/ink/SealscriptAbility.js` | none | BrushStroke (Round), InkDiffusion | **Done (2026-12-09)**, pictures match with the seed forced (the reference's glyph choice is unseeded). |
| godspear | lumen | `abilities/lumen/GodspearAbility.js` | none | Caustics, LightShaft | **Done (2026-12-09)**, pictures match (stage dust coupling not ported, 2f). |
| photonlattice | lumen | `abilities/lumen/PhotonLatticeAbility.js` | `photon_beam` | decals | **Done (2026-12-09)**, pictures match. |
| refractcascade | lumen | `abilities/lumen/RefractCascadeAbility.js` | `cascade_beam` | Mirror | **Done (2026-12-09)**, pictures match (native panes lighter grey: ambient). |
| solarlens | lumen | `abilities/lumen/SolarLensAbility.js` | none | Caustics, GroundField, LensFlare, Shell | **Done (2026-12-10)**, pictures match. |
| tectonic | stone | `abilities/stone/TectonicAbility.js` | `tectonic`, `tectonic_rubble` (native only) | Shell | **Done (2026-12-09)**, pictures match. |
| bubblecage | tide | `abilities/tide/BubblecageAbility.js` | `thin_film` | GroundField, Shell | **Done (2026-12-09)**, pictures match (thin film is purely additive in the reference, nothing lost). |
| torrent | tide | `abilities/tide/TorrentAbility.js` | `deflection_sheet` | GroundField, Tube | **Done (2026-12-09)**, pictures match. |
| grovecall | verdant | `abilities/verdant/GrovecallAbility.js` | own `grovecall.wesl` | Curtain (SHAFT/SCATTER), GrowthField | **Done (2026-12-09)**; the ports draw the trees, the reference's don't compile (2g). |
| thornwake | verdant | `abilities/verdant/ThornwakeAbility.js` | own `thornwake.wesl` | FilamentPaths, GrowthField | **Done (2026-12-09)**; the ports draw the thorns, the reference's don't compile (2g). |
| vinelash | verdant | `abilities/verdant/VinelashAbility.js` | `vine_bark` | Swarm, Tube (VINE) | **Done (2026-12-09)**, pictures match. |
| singularity | void | `abilities/void/SingularityAbility.js` | `singularity`, `singularity_horizon` | Distortion, GroundField, Swarm | **Done (2026-12-09)**; three.js matches, native lens leaves the well unbent (2f). |
| soulchain | void | `abilities/void/SoulchainAbility.js` | `ghost_iron` | FilamentPaths (LINK mode) | **Done (2026-12-09)**, pictures match (iron slightly darker: no environment map). |

All of them also use the shared impact effects: bursts, decals and fissures.

**Suggested order:**

1. Fix the copies test (2d).
2. Check the 12 drafts.
3. Portal, then astralgate.
4. Spells that need no new module: runeseal, sealscript, arcanevolley, prismlance, sanguinepact,
   photonlattice, tectonic, bubblecage, torrent, grovecall, thornwake, vinelash, singularity,
   soulchain.
5. Mirror, then blackice and refractcascade.
6. LightShaft and godspear.
7. LensFlare and solarlens.

Most spells are independent of each other, so two people can split them by file.

### 2d. The copies test (fixed 2026-12-09)

`astral_stone` now has both halves: the native `.wesl` was checked against the reference
material and copied across, and `threejs/src/materials/astral_stone.ts` was written
(`astralStoneMaterial()`, `syncAstralStone(u, point, normal)`). The copies test passes. The
reference's shadow-pass depth material (the same gate clip in the shadow map) has no
counterpart in either engine.

### 2e. Open issues in finished work

These were seen in pictures and haven't been fixed. Each one needs a look; some may be fine.

- ~~Native bursts draw over or under the wrong things~~ **Fixed 2026-12-10.** Bevy sorts
  see-through shapes by the view depth of the transform's centre plus `depth_bias` (so a render
  order counts as metres). Bursts had no transform, so they sorted from the caster. Native bursts
  now set `transform.translation` to their position each frame and use `DEPTH_BIAS = 60` (order 14
  plus a margin, below the screen flash at 100 and the lens flare at 3000); three.js bursts take
  their position too and keep renderOrder 14. dragonbreath and pyroclasm now layer as the
  reference; ice, thunder, meteor and sinkhole unchanged. Left: against other order-14 non-additive
  shapes (the prism, silence's rim, a blended Shell) native bursts always draw last, where the
  reference sorts by distance; nothing showed it. A true fix needs an engine sort key of (render
  order, distance).
- ~~The native travelling cast light doesn't show on the floor~~ **Fixed 2026-12-10.** Native
  spell lights were about 3.7× too weak against the sun: the engine's `LUMENS_PER_UNIT` (620 cd a
  unit) assumes effects authored against a sun of about 10 (Ultra Elements), while this reference's
  lights are set against its sun of 2.6. `systems.rs` `sync_lights` now multiplies each light by
  `LIGHT_UNIT = 10.0 / 2.6`; the engine is unchanged. A second cause was the picture tool: the
  first native `z3d shot` of a headless run draws without the effect lights (every later shot of
  the same frame has them). This is an engine bug (`crates/z3d_engine/src/agent/shot.rs`, or the
  camera's projection/frustum, which are built at aspect 1.0 until the first shot), not fixed;
  `~/spellwork/shotnx.sh` now takes a throwaway shot first.
- ~~firewhip cracks late~~ **Closed 2026-12-10: not a bug.** Logged in each engine, the crack
  fires at age 0.767 s in the reference (hooked `_fireCrack`), native and three.js alike; the
  reference's Tube WHIP maths puts the first crossing at 0.755 s, landing on the next frame. The
  reference pictures labelled 0.62–0.68 s were really taken at 0.75–1.06 s (see Picture timing).
- ~~three.js shrapnel casts no shadows~~ **Closed 2026-12-10: the test arena, not the pack.** The
  three.js arena sun's default shadow camera covers about ±5 m and shrapnel lands 15.4 m out. With
  a wider shadow camera (section 4) its fragment shadows show and match native.
- ~~The EARTH cast burst is opaque grey~~ **Closed 2026-12-10: not a bug.** The EARTH branch is
  identical to the reference and additive in both ports. Seen against the horizon from a low
  camera it is as see-through in all three, with the same brightness over its background. It
  only looked solid because the arena floor is flat and dark; in the reference the blue floor and
  the character show through it.
- ~~eclipse's grade doesn't reach effects~~ **Fixed 2026-12-10.** The grade now also runs in the
  particle, Shell and umbra shaders, in the reference's display space (ACES filmic at exposure
  1.05 plus sRGB, graded, mapped back by the exact inverse). Added light is graded as if over
  black. The corona is blue-white in both ports (bright-pixel mean, wide 1.6 s: reference 202,213,226;
  native 193,205,220; three.js 200,209,220). With no grade held every helper returns its input.
- ~~fissure_lips and hook_hole need a re-look~~ **Closed 2026-12-10, no change.** fissure_lips
  (meteor) normals drawn as colour match in both engines and match the reference's flat shading;
  hook_hole (silence) is unlit, so normals don't matter. The lips read about 1.4× brighter natively
  with a test albedo, the same ratio as the floor: arena lighting.
- **Module modes no spell draws, so never checked in pictures** (updated 2026-12-10; the rest of
  the old list was drawn by the last spells and matched): Distortion's edge pass, Shell CONE,
  Caustics CUSTOM, Tube ARC, BrushStroke Split, LightShaft SINGLE/RING/SCATTER and motes, and
  Projectile LINE, HOMING, LISSAJOUS and the AUTO stagger. No spell needs them; a game that
  drives a module directly might.
- ~~Native cast-light brightness not measured~~ **Measured 2026-12-10.** Light numbers match in
  reference units (wildfire 0.3 s: native 18.15, three.js 17.27). With the native floor's
  roughness set to three.js's 0.9, the light added over the empty floor (tone mapping undone) was
  0.24–0.30 of three.js before the fix and is 0.85–0.95 after it, with the same falloff, in
  wildfire, sporefall and balllightning. The rest is the arenas' ambient and sun highlight.

### 2e+. Recheck after the Distortion decode fix (2026-12-09)

The reference clears its offset buffer with (0.5, 0.5, 0) at alpha 0, and three.js's WebGL
renderer premultiplies the clear colour by alpha, so the buffer really starts at zero. Where an
emitter's coverage `a` is below 1 the decoded offset therefore leans `-(1-a)·mag·a` down and to the
left (this draws the floor ring round singularity's hole). `vfx/distortion.wesl` now decodes as the
reference does. This changes every Distortion spell, mostly at soft edges: resonance, slipstream,
astralgate, chronofracture, spellbreak, entropy, stasisfield, magma, pyroclasm, sunspear,
thunderclap, voidrift, singularity. All 13 were rechecked against the reference in pictures after
the fix (2026-12-10), wide and close up, covering LENS, HEAT, SHOCK, BLADE and REFRACT: every one
still matches, and astralgate matches better (the torn step on the ring's right side at the
opening now shows, as in the reference). Nothing else needed changing.

### 2f. Known differences from the reference (decided, to be listed in the skills)

- **Camera shake** takes only an amount. The reference's decay and frequency arguments are dropped.
- **Native `light_shimmer`** takes no settings, so spells copy the values they need into their own struct.
- **Spells take the game's lighting.** The native test arena has weak ambient light, so faces
  away from the sun look near-black there.
- **Native refraction** (blend Refract) bends only the solid scene behind it, not other effects.
  magma is the most visible case: the reference's HEAT haze bends the bright pool into tall
  flame-like tongues over its far half (three.js has them, native doesn't).
  astralgate: in the reference and three.js the LENS at the gate pinches the opening tear to a
  point (0.45–0.65 s) and doubles the lower rim later; natively the tear shows as a growing disc.
  Visible in voidrift: natively the Distortion LENS doesn't bend the portal, so the rift's far half
  isn't pulled away at the line where the floor crosses the lens plane, as it is in the reference
  and three.js.
- **Projectile bodies get their true normal.** The reference's `mat3(instanceMatrix)` leans a
  stretched body's normal towards its long axis. Not visible at picture scale in magma or geyser;
  sunspear and hail rebuild it in their own shaders. A general fix would be for Projectile to pass
  each body's axis: leaned = normalize(N + (st²−1)(N·A)A).
- **astralgate:** the shadow pass isn't clipped by the gate plane in either engine (the
  reference gives the bodies a depth material with the clip). No orphan shadows showed in pictures.
- **bloomburst:**
  - After the release, the shed petals (alpha near 0) still write depth, and the pollen volume
    shows that differently in each: dark upright bud shapes in the reference, petal shapes in
    three.js, none natively (the hull reads only the opaque depth prepass).
  - The reference flowers receive shadows but don't cast them; natively the field's shadows are
    off (one switch).
  - The petal's backlit glow uses the world-space view direction (as feather.wesl), where the
    reference mixes view space with a world-space light, so it differs slightly with the camera.
- **prismlance:** the prism doesn't refract in the reference either: it reads an environment
  probe mixed with two sky colours, so the port uses `env_reflect` (the stand-in sky, not the
  reference's sky picture). The chips have the scene look off as in the reference build, so
  `colorChipScene` does nothing.
- **soulchain:** `ironEnv` does nothing (no environment map), so the ghost iron reads slightly
  darker and less blue than the reference, as HardSurface metal does.
- **vinelash:** `barkEnv` does nothing (no environment map). The reference's `uRidge` is never
  read by its own shader, so the port drops it; `barkRidge` still acts through `uDepth`.
- **grovecall:** the shafts hang off the game's sun, so they slant differently from the
  reference stage's sun (azimuth 2.95, elevation 0.6). With that sun forced in, slant, reach and
  placement match. The shared `GLOW_GAIN` makes the soft shaft edges look wider and flatter than
  the reference's narrow bright cores (native and three.js agree).
- **godspear:** the reference patches its stage's DustMotes cloud so room dust lights up in the
  shafts; that cloud is stage, so `dustGain`, `dustTint`, `dustSwell` and `colorDust` do nothing.
  The shafts lean towards the game's own sun, so a high sun gives near-upright shafts.
- **LightShaft:** natively the march stops only at the opaque depth prepass, so shafts pass
  through depth-writing transparent effects; three.js stops at them, like the reference.
- **Mirror:** the reflection is the stand-in sky only (`env_reflect` along the mirrored camera's
  rays): no scene objects, no parallax, and its brightness follows the game's ambient light, so
  native and three.js panes differ by the arenas' ambient. A screen-space reflection was ruled
  out: three.js can read depth only under its own fragment, so it would paint wrong pixels. No
  reflection budget: `resolution`, `priority` and the budget do nothing and reflections are never
  stale. A single-sided mirror seen from behind shows only its base colour. So blackice's sheet
  doesn't reflect the caster or the room, and refractcascade's panes don't reflect the room.
- **sealscript:** up close, faint pale bristle seams show inside strokes (native more than
  three.js); the reference strokes are solid. Not visible at normal distance. The reference picks
  glyphs with unseeded `Math.random`, so its glyphs differ from a seeded cast's.
- **singularity:** natively the lens bends only the opaque scene, so the horizon, streams, motes,
  funnel and bursts stay unbent and the flip arch doesn't form. At full strength the lens samples
  1–3 screen widths away, so what fills the hole comes from the frame's border and depends on the
  arena.
- **LensFlare:** occlusion runs per fragment with exact full-resolution depth (Bevy's depth
  prepass is fragment-only): the same answer as the reference's per-vertex test, more fill cost on
  the big ring and streak quads, slightly steadier than its filtered half-resolution prepass. No
  "no depth buffer" fallback (both engines always have depth).
- **rime:** native plates neither cast nor receive shadows (the reference has them receive only;
  a native field's shadows are one switch, and a cast shadow would be the flat, un-rolled plate).
- **brinelock:** `iceEnvIntensity` does nothing (no environment map).
- **Portal `writeDepth`** draws only the solid hole: the rim and cracks vanish too, because the
  reference discards everything with alpha below 0.5. Kept on purpose.
- **Scene hooks** don't change the game's own materials or sun.
- **Grade hook (eclipse):** applied to the stage, every particle system, every Shell and eclipse's
  umbra, in the reference's display space whatever tone mapping the game uses. Other shapes
  (bursts, Tube, decals) stay ungraded while a grade is held.
- **Native ghost figures** (TimeControl) are a stand-in shape. There's no caster hook natively.
- **HardSurface metal has no environment map,** so `envIntensity` is unused and steel looks
  darker than in the reference. quench's light colour stays `lightColor`.
- **No image textures** in shared shaders. The reference's noise textures became noise
  functions, and canvas textures are worked out in the shader.
- **Kept on purpose, because the reference does it too:**
  - skyfracture's fracture lines are never drawn.
  - The Shell rim is unlit unless `view_rim` is set.
  - broodburst's husk-interior branch never runs.
  - The sawline blade pivots on its rim.
  - Growth fields ignore Spellbreak disruption. There's a default-off switch:
    `set_growth_disrupt` natively, `growthDisrupt.enabled` in three.js.

  Details are in Appendix B, "Reference quirks kept on purpose".

### 2g. Decided: grovecall's trees and thornwake's thorns are drawn

Both reference growth materials call `fbm3` but never include `noiseGLSL` in their `common`
(UmbralSpears does), so they fail to compile in the reference (`'fbm3' : no matching overloaded
function found` in its console). The reference shows only their shadows, plus the shafts, vines,
decals, particles and burst. The ports draw the trees and thorns, because the code clearly means
them to be seen. Decided 2026-12-10: keep drawing them. Unlike skyfracture, whose undrawn
fractures come from the spell's own settings, this is a build error in the reference (a missing
import), and a grove spell without its grove is broken. The skills list it.

## 3. After the ports: finishing the pack

Status (2026-12-10):
- Skills: both now have a "Differences from threejs-vfx" section (user-facing, from 2f). The
  native one replaced the shorter refraction line in "What to know".
- `pack.toml` has the same fields as the other packs. `z3d pack check packs/spellbook` passes
  (crate builds in a Z3D game, TypeScript compiles with the skill's sample).
- `cargo check -p z3d_pack_spellbook` clean (no pack or engine warnings), `cargo test -p
  z3d_pack_spellbook` passes (67 unit tests, copies, doctests), the CLI's
  `packs_skills_match_the_engine` passes, tsc clean.
- Every spell casting in both engines: an all-spells smoke mode (`ALL=1` native,
  `VITE_ALL=1` three.js) in the test arenas casts each spell in turn and logs
  `SMOKE <spell> start/done/error/timeout`. Result (2026-12-10): all 100 spells start and
  finish in both engines (seed 7, 0.7 of range), with no errors, timeouts, shader errors or
  warnings in either log.
- Native cast-light brightness: measured and fixed (2e).

1. **Skills:** finish the "differences" section in both skills. Use 2f plus anything new you find.
   - `packs/spellbook/z3d/skills/z3d-pack-spellbook/SKILL.md`
   - `packs/spellbook/threejs/skills/z3d-pack-spellbook/SKILL.md`

   Both are drafted, about 250 lines each: casting API, the 100-spell table, tuning, checking.
2. **Pack files:** check that `packs/spellbook/pack.toml` is complete. Then run:
   ```bash
   z3d pack check packs/spellbook
   ```
   Also run the CLI's skill checks.
3. **Recheck everything:**
   - native cargo check (below)
   - tsc in a three.js arena
   - `cargo test -p z3d_pack_spellbook` (it includes the copies test)
   - every spell casting in both engines
4. **Measure** native cast-light brightness against three.js.

Checks:

```bash
cargo check -p z3d_pack_spellbook
```

```bash
cargo test -p z3d_pack_spellbook
```

For tsc, run `npx tsc --noEmit -p .` inside a three.js test game. See section 4.

Run only these targeted tests. The full workspace test suite takes about 30 minutes.

## 4. Checking a spell in pictures

A spell counts as done when pictures at the same times after the cast show the same thing in all
three: the reference, the native port and the three.js port. Compare:

- shape and size
- motion stage (travel, impact, fade)
- colours and brightness
- layering (what draws over what)

Take a wide shot at several times through the spell's life, plus close-ups.

**The reference.** Clone threejs-vfx, `npm install`, and run it on port 5198:

```bash
npx vite --port 5198
```

Two local edits stop its lil-gui editor panel from getting in the way of screenshots:

- `src/core/App.js` imports a do-nothing `GUI` stand-in in place of `../ui/Editor.js`.
- `vite.config.js` aliases `lil-gui` to the same stand-in.

The script `shotr.mjs` (Appendix C) drives it with Playwright: it calls `window.app.abilities.cast`
and takes screenshots on the wall clock. Its pictures always run a little late, so compare by
content, not by exact time.

**Native test game.**

1. Make a game with `z3d new <folder>`, then, inside it, run `z3d pack add <path to packs/spellbook>`. A pack's folder works as the source.
2. Replace `src/lib.rs` with the arena below.
3. Set `assets/scenes/main.bsn` to the scene below.

The arena casts the spell named in `SPELL` from the origin towards -z, 0.7 of its range away
(`DIST` overrides that, `SEED` sets the seed), and casts again on jump.

```rust
mod packs;

use z3d_engine::prelude::*;
use z3d_pack_spellbook::{Cast, CastState, Spellbook};

#[z3d_engine::main]
pub fn main() -> AppExit {
    App::new()
        .add_plugins(Z3dPlugins::new(include_str!("../z3d.toml")).version(env!("CARGO_PKG_VERSION")))
        .add_plugins(packs::Packs)
        .insert_resource(ClearColor(Color::srgb_u8(0x12, 0x18, 0x20)))
        .add_systems(Update, (cast, report))
        .run()
}

fn cast(mut commands: Commands, book: Res<Spellbook>, actions: Res<Actions>, mut done: Local<bool>) {
    let spell = std::env::var("SPELL").unwrap_or_else(|_| "featherfall".into());
    let Some(info) = book.info(&spell) else { return };
    if *done && !actions.just_pressed("jump") {
        return;
    }
    *done = true;
    let dist = std::env::var("DIST").ok().and_then(|d| d.parse().ok()).unwrap_or((info.range * 0.7).max(info.min_range));
    let seed = std::env::var("SEED").ok().and_then(|d| d.parse().ok()).unwrap_or(7);
    commands.spawn(Cast { spell, from: Vec3::ZERO, to: Vec3::new(0.0, 0.0, -dist), seed });
}

fn report(casts: Query<&CastState, Changed<CastState>>, mut last: Local<String>) {
    for state in &casts {
        let now = format!("{:?} {:?}", state.phase, state.error);
        if now != *last {
            info!("cast: {now}");
            *last = now;
        }
    }
}
```

```text
// The spellbook's test arena.
#World
Children [
    #Floor
    Mesh3d(Plane3d { half_size: Vec2 { x: 60.0, y: 60.0 } })
    MeshMaterial3d(Color::srgb(0.098, 0.122, 0.153))
    --
    #Sun
    DirectionalLight { illuminance: 6000.0, shadow_maps_enabled: true }
    Transform::from_xyz(-4.5, 7.8, 4.4).looking_at(Vec3::new(0.0, 0.0, 0.0), Vec3::Y)
    --
    #Camera
    Camera3d
    Transform::from_xyz(-6.02, 5.66, 8.80).looking_at(Vec3::new(0.0, 1.35, 0.0), Vec3::Y)
]
```

**three.js test game.**

1. Make a game with `z3d new <folder> --target web --engine threejs`, then, inside it, run `z3d pack add <path to packs/spellbook>`.
2. Replace `src/game/game.ts` with the arena below. It uses the same camera, sun and floor as the native arena.

```ts
import * as THREE from "three/webgpu";
import { state, type Game } from "../z3d";
import { Spellbook } from "../packs/spellbook";

export async function setup(game: Game): Promise<void> {
  const { scene, camera } = game;
  scene.background = new THREE.Color(0x121820);
  camera.fov = 46;
  camera.updateProjectionMatrix();
  camera.position.set(-6.02, 5.66, 8.8);
  camera.lookAt(0, 1.35, 0);

  const sun = new THREE.DirectionalLight(0xe8f3ff, 2.6);
  sun.position.set(-4.5, 7.8, 4.4);
  sun.castShadow = true;
  scene.add(sun);
  scene.add(new THREE.HemisphereLight(0x8ea8d8, 0x191f27, 0.5));

  const floor = new THREE.Mesh(new THREE.PlaneGeometry(120, 120), new THREE.MeshStandardMaterial({ color: 0x191f27, roughness: 0.9 }));
  floor.rotation.x = -Math.PI / 2;
  floor.receiveShadow = true;
  scene.add(floor);

  const spellbook = await Spellbook.create(game);
  const spell = (import.meta.env.VITE_SPELL as string | undefined) ?? "featherfall";
  const log = state("Arena", { spell, cast: "", error: "" });
  if (!(await spellbook.warm(spell))) {
    log.error = "couldn't load";
    return;
  }
  const info = spellbook.info(spell)!;
  const dist = Number(import.meta.env.VITE_DIST ?? Math.max(info.range * 0.7, info.minRange));
  const seed = Number(import.meta.env.VITE_SEED ?? 7);
  const cast = () => spellbook.cast({ spell, from: new THREE.Vector3(0, 0, 0), to: new THREE.Vector3(0, 0, -dist), seed });
  let current = cast();
  game.each(() => {
    if (game.input.justPressed("jump")) current = cast();
    log.cast = current.phase;
    log.error = current.error ?? "";
  });
}
```

To work on the pack source live, point the game's `src/packs/spellbook` at
`packs/spellbook/threejs/src` with a symlink.

**Taking pictures.** The scripts in Appendix C drive both games headless with `z3d run --headless`,
`z3d pause`, `z3d step --seconds` and `z3d shot`. Use `RECAST=<seconds>` for exact timing: the
script lets the first cast play out, casts again while paused, and times the pictures from that
second cast. This also tests a pooled spell's second use, which has caught real bugs: anything
hidden in `on_destroy` must be shown again in `on_spawn`.

**Arena differences to ignore:**

- The three.js arena sun's shadow camera is about ±5 m, so a spell 15 m out casts almost no
  floor shadows there. To judge shadows on far zone spells, add after `sun.castShadow = true`:
  ```ts
  const sc = sun.shadow.camera; sc.left = -26; sc.right = 26; sc.top = 26; sc.bottom = -26; sc.far = 80;
  sun.shadow.mapSize.set(4096, 4096);
  sun.target.position.set(0, 0, -12); scene.add(sun.target);
  sun.position.set(-4.5, 7.8, -7.6);
  ```

- The native floor is glossier, so a spell's point light shows natively as a tall streak where
  three.js and the reference show a round pool.
- The reference adds bloom.
- The reference's stage has a character and a different floor.

The screen flash is not one of these: it was matched to the reference.

## 5. Rules for this work

- **Port faithfully:** same maths, constants, timings and setting names. Don't simplify, don't
  "improve", don't drop layers. When something can't carry over, write down exactly what.
- **Comments are short and plain,** and say what the code does or why. Write "the reference's X"
  when pointing at the original. No comments about the porting process.
- **Keep the crate compiling** after every file. Several people may build it at once.
- **three.js:** imports come from `three/webgpu`. No `ShaderMaterial`, no `onBeforeCompile`, no
  GLSL strings, no `// @ts-nocheck` in spell files. All custom shading goes through a `.wesl` file
  and `this.shape(...)`.
- **The reference's own stage is not part of the pack:** its environment, ground, character
  controller, post-processing, HUD and editor. A spell that recolours the reference's floor or sky
  does it with a shape of its own drawn over the game's floor.

## 6. Uncommitted files that belong to this work

- `packs/spellbook/`: the whole pack. Its `LICENSE-threejs-vfx` is the reference's MIT licence.
- Engine:
  - `crates/z3d_engine/src/vfx/shapes.rs`: `depth_write` and `depth_always` on `ShapeDesc`.
  - `crates/z3d_engine/src/vfx/render.rs`: an empty pool now draws one zero-size triangle, so
    there are no "mesh contains no vertices" warnings.
  - `crates/z3d_engine/src/vfx/fx.wesl`, `crates/z3d_engine/src/vfx/mod.rs` and the new
    `crates/z3d_engine/src/vfx/lit.wesl`: shader helpers, the lit path and blend modes used by the
    pack.
- three.js host: `crates/z3d_cli/src/threejs/host.mjs`.

The repo has other uncommitted changes that aren't part of this pack (Zetta, terrain, skills). Run
`git status` and look at the diffs before committing anything.

---

## Appendix A: porting rules and conventions

`REF` is your checkout's `src/` folder of threejs-vfx. `PACK` is `packs/spellbook`.

**The worked example, read it first, all of it:** Featherfall.
Reference: `REF/abilities/aether/FeatherfallAbility.js`, `REF/materials/FeatherMaterial.js`.
Port: `materials/feather.wesl` (shared shader), `materials/feather.rs` + `abilities/aether/featherfall.rs`
(native), `materials/feather.ts` + `abilities/aether/featherfall.ts` (three.js). Also read `runtime.rs`
(the `Ability` trait, `CastCtx`, `Fx`), `uniforms.rs`, `particles.rs`, and on the three.js side `ability.ts`,
`wesl.ts` (how a `.wesl` file becomes a three.js material), `particles.ts`, `index.ts`.

### The shader: one `.wesl` file for both engines

Edit it in the native crate (`PACK/z3d/crate/src/<dir>/<name>.wesl`), then copy it to the
same path under `PACK/threejs/src/` (the copies test keeps them equal).

Shape of a file (see `materials/feather.wesl`):

```wgsl
import bevy_pbr::render::mesh_view_bindings::view;
import z3d_engine::vfx::fx::{fx, time, floor_height};
import z3d_pack_spellbook::shaders::noise::{fbm3, snoise};
import z3d_pack_spellbook::shaders::common::{glow, soft, light_dir};

struct Vertex { @location(0) position: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) a: vec4<f32> }
struct Out { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32>, @location(1) uv: vec2<f32> }

@vertex fn vertex(v: Vertex) -> Out { ... o.clip = view.clip_from_world * vec4<f32>(world, 1.0); ... }
@fragment fn fragment(in: Out) -> @location(0) vec4<f32> { ... }
```

Hard requirements (the three.js loader parses the file with simple patterns):

- Exactly one `@vertex fn` taking **one struct** and returning **one struct**, and one `@fragment fn` taking
  that output struct and returning `@location(0) vec4<f32>`. (A shape may have no `@vertex` at all: then the
  engine places the mesh by its transform and the fragment function takes `VertexOutput` with
  `position`, `world_position: vec4`, `world_normal`, `uv`; natively import it from
  `bevy_pbr::render::forward_io::VertexOutput`, and give the mesh normals and uvs.)
- Vertex inputs: `@location(0) position: vec3`, `@location(1) uv: vec2` (optional), `@location(2..7)` =
  the mesh's extra attributes fx0..fx5 (`vec4` each; natively `ATTRIBUTE_FX[0..6]`, in three.js geometry
  attributes named `fx0`..`fx5`). Only declare inputs the mesh really has. No normals: derive them in the
  shader (`flat_normal(world)`, or analytically).
- The output struct must have `@builtin(position)`; a **lit** shape must also have a field `world: vec3<f32>`
  (its world position) and compute `clip = view.clip_from_world * vec4(world, 1.0)`.
- An entry shader that calls `u_*()` must import `fx` from `z3d_engine::vfx::fx` even if it doesn't use `fx`
  itself (natively it fails at run time otherwise).
- One `import` per line ending in `;`. Allowed imports, and nothing else:
  `bevy_pbr::render::mesh_view_bindings::view` (use only `view.world_position`, `view.clip_from_world`,
  `view.view_from_world`, `view.clip_from_view`, `view.viewport.zw` (pixels), `view.exposure`);
  `z3d_engine::vfx::fx::{fx, time, floor_height, emit}` (`fx.sun_dir.xyz`, `fx.sun_color.rgb`,
  `fx.ambient.rgb`, `fx.globals.z` = the shape's opacity);
  `z3d_engine::vfx::scene::{soft_fade, scene_view_z, view_z, screen_uv, env_reflect, scene_color}`;
  `z3d_engine::vfx::lit::{Surface, surface_new, shade}`;
  the pack's own libraries `z3d_pack_spellbook::shaders::noise::{...}` and `...::common::{...}` (read both
  files: hashes, snoise, fbm3/4, ridged, curl_noise, voronoi2, rot2; glow, glow_units, light_dir,
  flat_normal, soft, fresnel_term, dissolve_mask, gradient4, aastep, glsl_mod, camera_position, view_dir,
  time-region helpers).
  Another pack `.wesl` file can be imported too (`z3d_pack_spellbook::<dir>::<file>::{...}`): natively it must
  be loaded as a library (one `load_shader_library!` line in `lib.rs`), and in three.js its text is passed in
  `includes: [text]` of the shape. Library files hold functions and consts only (no entry points).
- Reading the scene behind the shape (refraction, heat haze): `scene_color(uv)` from
  `z3d_engine::vfx::scene` (`vec3`, uv from `screen_uv(in.clip)` plus your offset), fragment stage only,
  with blend Refract (native `FxBlend::Refract`, three.js `blend: "refract"`; return
  `vec4(color, 1.0)` for the fully replaced pixel, or premultiplied colour and alpha). No image textures:
  see "What changes".
- The shape's numbers are **not** declared in the file: every field `foo_bar` of the shape's uniform struct
  is read as `u_foo_bar()` (arrays: `u_name(i)`). The accessors are generated in both engines.
- Spells work in **cast space: the floor is at height 0**. A vertex function that computes world positions
  itself must add `floor_height()` to the height at the end (as feather.wesl does). Shapes without `@vertex`
  are lifted by their transform automatically.

GLSL to WESL:

| reference | here |
|---|---|
| `uTime` (frame clock) | `time()` |
| `uFoo` | `u_foo()` |
| `gl_FragColor = vec4(rgb, a)` additive material | `return vec4<f32>(glow(rgb) * a, 0.0);` with blend Add |
| ... normal-blended material | `return vec4<f32>(glow(rgb), a * fx.globals.z);` with blend Blend |
| premultiplied / custom One, OneMinusSrcAlpha | `vec4(glow(rgb) * a, a)` with blend Premultiplied |
| soft particles / depth fade against the scene | `soft(in.clip, view_depth, distance)`, shape reads depth; `view_depth` = `view_z(world)` passed from the vertex stage |
| a patched `MeshStandardMaterial` / `MeshPhysicalMaterial` (`onBeforeCompile`) | fill a `Surface` (`surface_new()`; color, alpha, normal (world), roughness, metallic, emissive, occlusion) and `return shade(s, in.world, in.clip);`. Added emissive: `s.emissive = glow_units(rgb)` |
| `uLightDir`, hand-made lambert/rim terms | `light_dir()`, keep the maths |
| env map / `envMap` / equirect lookups | `env_reflect(dir, roughness)` (a stand-in sky; keep the fresnel weighting) |
| `flatShading` / `dFdx` normals | `flat_normal(world)` |
| `mod(x, y)` | `glsl_mod(x, y)` (WGSL `%` truncates) |
| `cameraPosition` | `view.world_position` (or `camera_position()`) |
| `#include <common>` lib functions, `shaders/lib/*.glsl.js` | already in `shaders/common.wesl` / `noise.wesl`; check names and argument order there. `timewarp.glsl.js` pieces: `time_region_falloff`, `time_region_clock` |
| `discard` | `discard;` (fine) |
| `gl_FrontFacing` | not available: use the sign of `dot(normal, view_dir(world))` |

WGSL reserved words can't be names: `cast`, `target`, `filter`, `sample`, `ref`, `active`, `mod`, `type`. WGSL is strict: no implicit int/float conversion (`1.0`, `f32(i)`), `let` for constants and `var` for
mutables, no `?:` (use `select(false_value, true_value, cond)`), no swizzle assignment (`v.xy = ...` is not
allowed: assign whole vectors or single components), matrices are column-major like GLSL,
`atan(y, x)` is `atan2(y, x)`, `inversesqrt` is `inverseSqrt`, `fract`, `mix`, `step`, `smoothstep`,
`clamp` are the same. Loops: `for (var i = 0; i < 4; i++) {}`. Derivatives (`dpdx`, `dpdy`, `fwidth`) only
in functions reached from the fragment stage. Texture-free noise only.

Brightness: `glow(c)` turns the reference's colour units into light in both engines (calibrated: native and
three.js now draw the same brightness; the reference itself looks a little brighter and softer because it
adds bloom). Don't add your own
gain factors. If a ported effect is clearly darker or brighter than the reference picture, say by how much
in the notes instead of compensating.

### Native half (Rust)

- A shape's numbers: `fx_uniforms! { pub struct FooU { age: f32, color: Vec3, wind: Vec2, rings: [Vec4; 4] } }`
  (see `uniforms.rs`; 80 vec4 slots a shape). Make the shape once with
  `fx.shapes.add(shape_desc::<FooU>("Label", mesh, "materials/foo.wesl", include_str!("foo.wesl"), FxBlend::Add, true))`
  (the last argument: the file has its own `@vertex`). `ShapeDesc` fields worth knowing: `double_sided`
  (default true), `reads_depth` (set it when the shader calls `soft`/`scene_view_z`), `depth_bias`,
  `shadows`, `depth_write` (a transparent shape that also writes depth: the reference's
  `transparent: true, depthWrite: true`; three.js `depthWrite: true`), `depth_always` (no depth test, the reference's `depthTest: false` or
  `depthFunc: AlwaysDepth`; combines with `depth_write`). Each frame: `FooU { .. }.set(fx.shapes.get_mut(id))`, and `shape.visible`, `shape.opacity`,
  `shape.transform` (for shapes without `@vertex`), `shape.set_mesh(mesh)` to replace geometry.
  `FxBlend::{Add, Premultiplied, Blend, Opaque}`.
- Meshes: `Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())` with
  `Mesh::ATTRIBUTE_POSITION`, `Mesh::ATTRIBUTE_UV_0`, `ATTRIBUTE_FX[n]` (`[f32; 4]` each), indices. Instanced
  reference geometry becomes one merged mesh (copy the per-instance attribute onto every vertex of the
  instance, as `feather_mesh` does).
- A spell: `impl Ability for Foo` (see `runtime.rs`): `new(fx)` makes shapes and particle systems once;
  `on_spawn`, `on_travel(dt)`, `on_impact`, `on_fade(dt, t)` (t 0..1 impact, 1..2 fade), `on_destroy`
  (hide your shapes), `impact_duration`, `fade_duration`, `light_shimmer`, `instance_count`; register it at
  the bottom of its file: `pub fn register(r: &mut Registry) { r.add::<Foo>("foo"); }` (the file's stub
  already has the empty `register`). The cast's state is `c: &mut CastCtx` (`origin`, `direction`, `side`,
  `length`, `front`, `u`, `position`, `age`, `impact_time`, `fade_time`, `light_boost`, `point_at(s)`); the
  spell's settings are `s: &Self::Settings` = the generated `settings::<Id>` struct (snake_case fields;
  colours are linear `Vec3`); the global multipliers are `fx.g` (`SpellbookSettings`): multiply by them
  exactly where the reference multiplies by `settings.global.*`.
- Particles: `fx.particles.get("spell.name", ParticleOptions { .. })` once, `fx.particles.sys(id).u.drag = ..`,
  `.set_gradient(..)`, `fx.emit(id, count, Emit { .. })`, `RateEmitter`. Same options, uniforms and emit
  parameters as the reference's ParticleSystem.
- Light, shake, flash: the cast's light follows `c.position` and the spell's `lightColor/Intensity/Radius`
  by itself; `c.light_boost += x`; `fx.shake(amount)`, `fx.rumble(amount, dt)`, `fx.flash(color, strength)`.
- Shared effects are `fx.bursts`, `fx.decals`, `fx.fissures` (see `effects/`), scene hooks `fx.hooks`,
  bent time `fx.time_field`. Shared vfx building blocks (`vfx/*.rs`) are plain structs a spell owns: made in
  `new(fx)`, driven each frame, hidden in `on_destroy`.
- Maths helpers: `math.rs` (`saturate`, `lerp`, `remap`, `smoothstep`, `damp`, `hash11`, `ease::*`,
  `envelope`).
- Check: `cargo check -p z3d_pack_spellbook`. Unit tests for pure maths are welcome
  (`cargo test -p z3d_pack_spellbook <name>`), never the whole workspace's tests.

### three.js half (TypeScript)

- The reference's JS ports almost line for line. A spell is
  `export default class Foo extends Ability` in `abilities/<school>/<id>.ts` (found by file name: no
  registry). Same hooks as the reference (`createShaders`, `createParticles`, `onSpawn`, `onTravel`,
  `onImpact`, `onFade`, `onDestroy`, `impactDuration`, `fadeDuration`, `lightShimmer`). `settings.<id>.<name>`
  and `settings.global.<name>` read as in the reference. `// @ts-nocheck` is not allowed in spell files, but
  `any` is fine where the reference's shapes are loose.
- A shape: `this.shape({ name, source: fooWesl, geometry, blend: "add" | "premultiplied" | "blend" | "opaque",
  lit?: true, readsDepth?: true, doubleSided?, depthWrite?, includes?, uniforms: { uAge: 0, uColor: new THREE.Color(), uWind: new THREE.Vector2(), uRings: [new THREE.Vector4(), ...] } })`
  with `import fooWesl from "./foo.wesl?raw"`. Uniform keys are the reference's names (`uFooBar` reads as
  `u_foo_bar()` in the shader); set them with `shape.u.uAge.value = ..`. The **same field list** as the
  Rust `fx_uniforms!` struct. `shape.mesh` (renderOrder, visible), `shape.opacity.value`. Geometry
  attributes: `position`, `uv`, `fx0`..`fx5` (instancing with `InstancedBufferAttribute` is fine here).
- Plain three.js meshes with standard materials (rocks, shards with `MeshStandardNodeMaterial`) are fine
  too: add them to `this.lifted` (a group at the real floor's height), not `this.group`.
- Imports come from `"three/webgpu"` (and `"three/tsl"` if you must). No `ShaderMaterial`,
  no `onBeforeCompile`, no GLSL strings: all custom shading goes through a `.wesl` file and `this.shape`.
- `rand()`, `randRange`, `randSign` from `random.ts`; `frame.uTime.value` is the shader clock;
  `getColor(hex)`; `Easing`, `saturate`, `envelope`, ... from `math.ts`; particles as in the reference
  (`this.ctx.particles.get(name, options)`, `.uniforms.uDrag.value`, `.emit(count, emit)`, `RateEmitter`).
  `this.ctx.shake.add(x)`, `.rumble(x, dt)`, `this.ctx.flash.trigger(color, strength)`, `this.lightBoost`.
- Check: `npx tsc --noEmit -p .` in a three.js test game whose `src/packs/spellbook` links to the pack's
  source. It must pass with no errors.

### What changes from the reference (decided; don't re-decide)

- The reference's own stage is not part of the pack: its `Environment` (floor shader, fog, sky picture, sun
  shadows setup), `Ground`, `CharacterController`, post-processing, HUD, editor, aim/zone indicators.
  `this.ctx.environment` / natively nothing: `registerShadowCasterWithPatch` does nothing; env map lookups
  are `env_reflect`. A spell that recolours or deforms the reference's floor or sky does it with a shape of
  its own drawn over the game's floor, or leaves that one layer out, written down.
- Image textures aren't available in shared shaders. The reference's noise textures become the noise
  functions; a canvas-made texture (a glyph, a gradient) is worked out in the shader instead. If your unit
  truly needs a picture, port everything else and write down what's missing.
- Post-processing hooks (`ctx.flash`) exist; bloom is the game's own.
- Layers (`LAYER.VFX`, `LAYER.WORLD`) don't exist: drop the calls.
- Pooling: natively the runtime pools instances; in three.js `index.ts` does. Module-level singletons in
  the reference (shared geometry caches) may stay module-level.

---

## Appendix B: notes on each finished module

Each module's builder wrote its section. Read the module's own files and its example spell before using it. `PACK` is `packs/spellbook`.

### Curtain (vfx/curtain.rs, vfx/curtain.ts) — example: abilities/aether/aurora
three.js:
  import { Curtain, CurtainMode, CurtainLayout, curtainParams } from "../../vfx/curtain";
  // createShaders():
  this.veil = new Curtain({ capacity: 16, segmentsX: 40, segmentsY: 18, mode: CurtainMode.RAIN, layout: CurtainLayout.LINE, floor: false, renderOrder: 8, name: "stormwall.sheets" });
  this.group.add(this.veil.object3D);
  this.shapes.push(...this.veil.shapes);   // required: gives its shaders the floor height
  // onSpawn: this.veil.roll(seed);  each frame: this.veil.setPlacement(anchor, along, up); this.veil.update(this.age, params);
  // also: .visible, .mode, .layout, .instanceCount, .drawCalls, .sheetPoint(index, params, out, across, height), .reset(), .dispose()
Native (made in the spell's new(fx)):
  use crate::vfx::curtain::{Curtain, CurtainLayout, CurtainMode, CurtainOptions, CurtainParams};
  let veil = Curtain::new(fx, CurtainOptions { capacity: 16, segments_x: 40, segments_y: 18, mode: CurtainMode::Rain, layout: CurtainLayout::Line, floor: false, render_order: 8.0, name: "stormwall.sheets".into() });
  // on_spawn: veil.roll(fx, Some(seed));  each frame: veil.set_placement(anchor, along, up); veil.update(fx, c.age, &CurtainParams { ..default() });
  // also: visible()/set_visible(bool), mode()/set_mode, layout()/set_layout, instance_count(), draw_calls(), capacity(), sheet_point(index, &params, across, height) -> Vec3, reset(fx)
CurtainParams field names are the reference's DEFAULTS in snake_case; colours are Vec3. mode and layout can change at run time.
Modes RAIN+LINE and SHAFT+SCATTER were only smoke-tested in three.js (with aurora's settings): check them against the reference when you port stormwall / grovecall.
SHAFT+SCATTER seen against the reference in grovecall, both engines (placement, bearings, staggered rise, drop down the light, canopy gaps, motes, fade): matches, no change needed.

### InkDiffusion (vfx/ink_diffusion.rs, .ts) — example: abilities/ink/inkbloom
three.js:
  import { InkDiffusion, InkMode, inkDiffusionParams } from "../../vfx/ink_diffusion";
  this.ink = new InkDiffusion(this.group, { mode: InkMode.SPLATTER, sources: 3, satellites: 16, renderOrder: 6, name: "splatterbrand.ink" });
  this.shapes.push(this.ink.shape);        // required
  // onSpawn: this.ink.roll(seed);  each frame: this.ink.setPlacement(centre, this.direction); this.ink.update(age, params);  onDestroy: this.ink.reset();
  // also: .setVisible(b), .age, .frontRadius(i), .sourcePoint(i, out), .satelliteSize(i), .satelliteReach(i), .satellitePoint(i, out), .satelliteAge(i), .dispose()
Native:
  use crate::vfx::ink_diffusion::{InkDiffusion, InkDiffusionParams, InkMode, InkOptions};
  let ink = InkDiffusion::new(fx, InkOptions { mode: InkMode::Splatter, sources: 3, satellites: 16, render_order: 6.0, name: Some("splatterbrand.ink".into()) });
  // on_spawn: ink.roll(fx, Some(seed));  each frame: ink.set_placement(centre, c.direction); ink.update(fx, age, &InkDiffusionParams { ..default() });  on_destroy: ink.reset(fx);
  // also: set_visible(fx, bool), age(), front_radius(i), source_point(i), satellite_size(i), satellite_reach(i), satellite_point(i), satellite_age(i)
mode, sources (1..4) and satellites (1..16) are fixed when the field is made; params.sources / params.satellites choose how many are live. update takes the cast's age in seconds. Point helpers read what update was last given. SPLATTER mode and the satellite helpers were only smoke-tested: check against the reference with splatterbrand.
splatterbrand (SPLATTER, 3 sources, 16 satellites): code compared line by line with the reference (shader, quad sizing, axes, dice, satellite_point/size/reach/age) and seen in pictures in both engines against the reference: mass, crown, teardrop satellites and their placement match; no change needed.

### BrushStroke (vfx/brush_stroke.rs, .ts) — example: abilities/ink/sumistroke
- three.js: this.brush = new BrushStroke(this, { strokes, bristles, samples, sides, tip: BrushTip.FLAT, renderOrder, name }) in createShaders. Native: BrushStroke::new(fx, BrushStrokeOptions { strokes, bristles, samples, sides, tip, name }) in new(fx).
- onSpawn / on_spawn: brush.roll(seed), then set_paper(up) and set_colors(a, b, c, d) if not the defaults.
- Every frame: lay out each stroke with brush.stroke(i) and its curve(p0..p3) or line(from, to, bow, lift), pressure(entry, swell, hold, exit), ink(load), timing(start, span), head(progress). Then brush.update(age, params) (three.js) / brush.update(fx, &params) (native). params: brushStrokeParams() / BrushStrokeParams::default() with the spell's values (native: paper is Option<Vec3>).
- A stroke with active = false is parked. set_stroke_count(n) limits how many draw.
- CPU mirrors: point_at(i, t), tangent_at, head_of(i), tip_point(i), pressure_of(i, t), width_at(i, t).
- reset() in onDestroy / on_destroy (native: reset(fx)). The shape starts hidden; update shows it.
- Round seen against the reference in sealscript: matches. Split is still not drawn by any spell.

### FoldMesh (vfx/fold_mesh.rs, .ts) — drafted spells: scrollward, origami (not checked yet)
- three.js: new FoldMesh(this, { pattern: FoldPattern.CRANE, layout: FoldLayout.LINE, capacity, segments, segmentsV, renderOrder, name }). Native: FoldMesh::new(fx, FoldMeshOptions { pattern, layout, capacity, segments, segments_v: Option, name }).
- Grid: about 24 for a crane; a scroll wants segments 12, segmentsV 48.
- roll(seed) in onSpawn only (native: roll(fx, seed)).
- Every frame, in this order: set_colors(paper, shade, transmit, ink, crease), set_basis(origin, direction, mirrored_side, length), update(age, params) / update(fx, &params).
- Pass the side mirrored (-side) to set_basis, as scrollward and origami do in the reference.
- params: foldMeshParams() / FoldMeshParams::default(). Folding is `progress` (0 flat, 1 folded; origami runs past 1 with foldStagger). Unroll uses payout (0..1), curl, core, paper, spoolClimb.
- Layouts: Line, Zone, Single. FoldPattern.UNROLL switches the mode. Custom crease table: setPattern(table) (three.js) / set_creases(&table) (native), at most 12 creases, root first; fanCreases(count, turns) / fan_creases.
- sheetPoint(index, params, out) / spoolPoint (native sheet_point(index, &params), spool_point). count = live sheets. reset() in onDestroy (native reset(fx)).
- Native colours only through set_colors (fold_mesh_colors() gives defaults); set_visible(fx, v).
- Seen in pictures against the reference (2026-12-09), both engines: CRANE/LINE (origami) and UNROLL/ZONE (scrollward) match. Cutout is 0, Blend with depth writing, the deckle's 0.82 alpha applies. Native `FoldMeshOptions` now has `render_order` (default 4, sets `depth_bias`), as the reference's constructor.
- Native FoldMesh was first built Opaque with a dithered fade (u_cutout 1). It has since been switched to FxBlend::Blend with `depth_write = true`, as three.js has it. Still to check against the reference in pictures, through scrollward and origami: that the cutout is 0 and the deckle edge's 0.82 alpha applies.

### Camera shake
shake.add / fx.shake take the amount only (the reference's decay and frequency arguments are dropped). Keep the reference's `* settings.global.cameraShake` where a spell has it (the reference multiplies twice too).

### TimeControl (vfx/time_control.rs, .ts; ghost material vfx/ghost.wesl) — example: abilities/aether/mirage
Regions (4 slots; places are cast space, floor added for you; sync EVERY frame):
- Native:
    self.region = TimeRegion::acquire(c, fx);            // on_spawn; None when full; given back when the cast ends
    // or TimeRegion::acquire_at(c, fx, hold) for a rewind reaching back before the cast
    if let Some(r) = &mut self.region {
        r.lock(fx.time - lag);                           // optional: move the moment it locked
        r.place(c.origin.with_y(h));
        r.sync(fx, &TimeRegionParams { radius, core, strength, rate });   // rate 0 hold, -1 rewind, 0.2 slow
    }
    r.hold(); r.weight_at(fx, p); fx.time_field.clock_at(fx.time, p, fx.floor); fx.time_field.weight_at(p, fx.floor); r.release(fx) to close early.
- three.js:
    this.region = this.borrow(timeField.acquire());      // null when full; acquire(now) for a rewind
    this.region?.lock(frame.uTime.value - lag);
    this.region.place(p)  (or region.centre.copy(...));  this.region.sync(this.warp);   // warp = timeRegionParams()
    timeField.clockAt(frame.uTime.value, p), timeField.weightAt(p), region.hold, region.weightAt(p).
- Particles follow regions by themselves.
- A shape of your own that should follow regions (untested): natively add `time_region_count: f32, time_region: [Vec4; 4], time_region_warp: [Vec4; 4]` to its uniforms and fill them each frame from `fx.time_field.uniforms()`; in three.js `uTimeRegionCount: 0, uTimeRegion: frame.uTimeRegion, uTimeRegionWarp: frame.uTimeRegionWarp` and copy `frame.uTimeRegionCount.value` into the count each frame. In the shader:
    import z3d_pack_spellbook::shaders::common::{time_region_falloff, time_region_clock, MAX_TIME_REGIONS};
    fn warped_time(clock: f32, world: vec3<f32>) -> f32 {
        var bent = clock;
        for (var i = 0u; i < MAX_TIME_REGIONS; i++) {
            if (f32(i) >= u_time_region_count()) { break; }
            let warp = u_time_region_warp(i);
            bent = time_region_clock(bent, warp, time_region_falloff(world, u_time_region(i), warp));
        }
        return bent;
    }
  `world` must be the real world position (cast-space position + floor_height()).
Clocks (same in both engines, snake_case natively): reverse_time(age, &ReverseParams{rate, turn_at, hold, back, floor}), reverse_rate(...) (emit only while > 0); TimeWarpClock::new(start), .advance(dt, rate, floor, ceiling), .now, .turned, .emit_dt(), .span_dt(); RewindGate::new(), .poll(time, mark) gives 1 / -1 / 0, .reset().
Recorder and ghosts:
- three.js (echostep):
    this.recorder = new TimeRecorder({ capacity: 150, bones: 96 });
    this.ghosts[i] = new GhostRig(this, { renderOrder: 4 + i });          // createShaders; ghost material by default
    onSpawn: const caster = findCaster(this); ghost.setSource(caster); if (this.recorder.source !== caster) this.recorder.attach(caster); this.recorder.clear();
    each frame: this.recorder.sample(now, rec, this.origin, quat)  (position/quat only used when there is no caster); this.recorder.trim(now, rec);
                const inTrack = this.recorder.poseAt(instant, ghost); ghost.place(pos, yaw); ghost.setScale(s); ghost.sync(look); ghost.visible = inTrack && look.fade > 0.002;
    look = ghostLook() (tint, deep, rimColor, bleach, fade, facing, rim, rimPower, glow, bandScale, bandSpeed, erode, erodeScale, edge, edgeGlow, seed). A material of your own: new GhostRig(this, { shape: this.shape(myShape(standInGeometry())) }) with a shader that has no @vertex (see mirage).
- Native (ghosts are always the stand-in figure; no caster hook):
    self.recorder = TimeRecorder::new(150);  self.ghosts.push(GhostRig::new(fx));     // in new; GhostRig::with_shape(fx, desc) for your own material on stand_in_mesh()
    each frame: self.recorder.sample(now, &RecorderParams { rate, window }, place, rotation); self.recorder.trim(now, &p);
                let inside = ghost.follow(fx, &self.recorder, instant);   // or ghost.place(fx, pos, heading)
                ghost.set_scale(fx, s); ghost.sync(fx, &GhostLook { fade, erode, seed, ..default() }); ghost.set_visible(fx, inside && fade > 0.002);
    Hide ghosts in on_destroy.
Afterimage material (materials/afterimage): native afterimage_shape(), afterimage_mesh((snaps + 1) * MAX_FINS) via set_mesh, afterimage_uniforms(s, g, &AfterimageState { origin, dir, side, length, age, seed, fade }).set(shape); three.js this.shape(afterimageShape(createAfterimageGeometry())), geometry.instanceCount = (snaps + 1) * MAX_FINS, syncAfterimage(shape, state).
three.js casts take an optional `caster: THREE.Object3D` (cast({ spell, from, to, caster })) reaching the ability as `this.caster`.

### Impact effects: bursts, decals, fissures (effects/*.rs, effects/*.ts) — examples: abilities/frost/ice, abilities/storm/thunder
- three.js: same as the reference. this.ctx.bursts.spawn(BurstMode.X, pos, opts), this.ctx.decals.spawn(DecalType.X, pos, opts), this.ctx.fissures.spawn(pos, opts). Positions in cast space (the systems add the floor).
- Native: fx.burst(BurstMode::X, pos, BurstOptions{..}), fx.decal(DecalType::X, pos, DecalOptions{..}), fx.fissure(pos, FissureOptions{..}, FissureSettings::from(meteor_settings)). Methods on Fx defined in the effects files. Colours are Option<Vec3>.
- three.js FissureSystem.spawn reads settings.meteor like the reference.
- Native soft fade (bursts, smoke particles) reads only the opaque depth prepass, so a shape that writes depth below the floor (sinkhole's funnel, depth_always + depth_write) doesn't count: a burst or dust inside the pit is cut at the floor plane. Sinkhole's EARTH burst shows natively as a rim only, where three.js and the reference show it as a pale mass filling the bowl (0.8–1.3 s).

### Procedural geometry (geometry.rs, geometry.ts)
Native: create_crystal_geometry / crystal(), create_shard_geometry, create_asteroid_geometry / asteroid_triangles, create_bolt_ribbon_geometry, create_beam_tube_geometry, create_beam_ring_geometry, RibbonGeometry::new(max_segments, frame, &mut rand) with build/clear/mesh. three.js: the reference's names. Attribute layout is documented at the top of geometry.ts. RibbonGeometry, beam tube, beam ring and shard were compile-checked only: compare with the reference when your spell uses them.
- RibbonGeometry with its frame (frame: true, BILLBOARD, camera_position, width_profile, count) compared line by line with the reference and seen in pictures as the meteor's fire hull (abilities/flame/meteor, 50 points): matches in both engines, no change needed. Asteroid geometry (facets 3) matches too.

### Picture timing
Measured 2026-12-10: each reference screenshot takes about 0.13 s and the delay adds up from one
picture to the next, so a later reference picture is later than its label by more (the one
labelled 0.62 s was taken at age 0.75–0.88 s, the one labelled 0.68 s at 0.93–1.06 s). Never
judge timing from reference pictures; to compare a moment, hook the reference's ability in the
page and log its age (as was done for firewhip's crack).
shotn.sh / shott.sh pause up to a second after the cast starts, so "seconds after the cast" run late and differ between engines. For exact times use the picture scripts in Appendix C with RECAST=<seconds>: they let the first cast play for RECAST seconds, cast again while paused and time the pictures from that second cast, exactly, in both engines (this also exercises a pooled instance's second use, which has caught real bugs: things shown in the constructor but hidden in on_destroy must be shown again in on_spawn). The reference's pictures (shotr.mjs) are on the wall clock and always a little late: compare by content.

### GroundField (vfx/ground_field.rs, .ts) — examples: abilities/void/nightfall, abilities/blood/plaguebloom
Native
- In new(fx): GroundField::new(fx, GroundOptions { mode: GroundMode::Pool, additive: false, depth_test: true, render_order: Some(5.0), marks: 12, name: Some("spell.part".into()), ..default() }).
- Each frame: field.update(fx, &GroundParams { centre: Some(p), yaw, radius, grow, recede, fade, seed, color_base, ..., noise_strength: g.noise_strength, noise_frequency: g.noise_frequency, noise_speed: g.noise_speed, opacity_scale: g.opacity, ..default() }). Defaults are the reference's.
- Then field.set_visible(fx, bool). Marks (POCK/RUT): field.clear_marks() in on_spawn, field.mark(x_over_radius, z_over_radius, fx.time, strength). on_destroy: set_visible(fx, false). Also mode(), mark_count(), visible(), set_additive(bool).
three.js — same as the reference
- new GroundField(this.group, { mode: GroundMode.POOL, additive, depthTest, renderOrder, marks, name }); update(params) with groundFieldParams() for a full default set or a partial GroundParams; setVisible, mark(x, z, frame.uTime.value, strength), clearMarks, setAdditive, dispose().
- A three.js spell can't name a field `floor` (Ability has one): nightfall uses `floorField`.
All ten modes were compared with the reference. RUNE seen in full again in runeseal (glyph rings, armature, tick collar, sigil, ignite, scorch, fade): matches.
- Marks a spell rewrites every frame (the reference keeps the Vector4 that mark() returns, as boulder's RUT samples): three.js keeps the returned slot; native can't hold it across frames, so keep the samples in the spell and each frame call clear_marks() and mark() them all again with their first times (abilities/stone/boulder).
- Draw order against a shape of the spell's own: a field's sort distance is its centre's, plus render_order (default 6, additive 8; bursts are 4). An own-@vertex shape has no transform, so set shape.transform.translation to where it is drawn (the shader ignores it) or its depth_bias can't be compared with a field's (abilities/stone/sinkhole).
- Disruption (Spellbreak): every mode reads the scene hooks' disruption field by itself (native fields disrupt_region / disrupt_power / disrupt_grain filled from fx.hooks.disrupt_uniforms() in update; three.js shares the hook's vectors). Seen against the reference in cyclone's SCOUR under a Spellbreak: drained grey and shard cells in all three.

### VolumeHull (vfx/volume_hull.rs, .ts) — examples: nightfall (DOME/VOID), plaguebloom (DOME/GAS_BOIL)
Native
- In new(fx): VolumeHull::new(fx, VolumeHullOptions { hull: HullShape::Dome, medium: Medium::GasBoil, max_steps: 48, shadow: None, additive: false, render_order: 12.0, seed: None }).
- Each frame: hull.place(position, Some(direction) /* or None */).set_size(x, y, z).set_fade(fx, k).sync(fx, &hull_block!(s, gas));
- Override one uniform after that: hull.u.height_bias = ...; hull.write(fx);  on_destroy: hull.set_fade(fx, 0.0). volume_hull_defaults(medium) gives a medium's default block.
- hull_block!(s, <prefix>) (in vfx/volume_hull.rs) reads the spell's prefixed settings; it has arms for gas, mist, sand, dune, flame, pyre, ash, pall, steam, cloud, pollen, spore, night. A spell with another prefix needs one more arm there (append-only edit, say so in your report).
three.js — same as the reference
- new VolumeHull({ hull, medium, prefix: "gas", maxSteps, shadow, additive, renderOrder, seed }), then this.group.add(hull.mesh). Each frame: hull.place(pos, dir?).setSize(x, y, z).setFade(k).sync(settings.<spell>, settings.global). Overrides through hull.material.uniforms.uX.value after sync. dispose() in the spell's dispose. volumeHullDefaults(prefix, medium, overrides).
Only 9 hull x medium pairs were drawn; each pair is its own shader variant, so a new pair may hit a compile error in volume_hull.wesl: fix it there (it's a bug in the module) and say so.

### Portal (vfx/portal.rs, .ts, portal.wesl) — example: abilities/void/voidrift (a slit lying in the floor plane, with a Distortion LENS at the same anchor); astralgate will use it as a flat disc
One shape, premultiplied: the interior is opaque (void + 3 parallaxing star shells + nebula), the rim/core/throat/cracks are added light. `open` is a threshold on a ragged field, not a scale. The portal bends nothing: pair it with a DistortionField LENS for the bent rim.
Native
- In new(fx): Portal::new(fx, PortalOptions { billboard: false, write_depth: false, render_order: 7.0, name: "voidrift.rift".into() }) (defaults: false, false, 6.0, "Portal").
- Each frame: rift.set_placement(anchor, along, up) (anchor in cast space; the plane's normal is along × up, up re-squared); rift.update(fx, &PortalParams { radius_x, radius_y, margin, open, seam, tear_jag, ..., color_nebula_b, ..default() }) (snake_case of the reference's update keys; defaults are its DEFAULTS; colours linear Vec3; star_scale_a/b/c etc. stay separate fields). on_spawn: set_visible(fx, true); on_destroy: set_visible(fx, false).
- Also: visible(), shape() (the reference's object3D), dispose(fx) (hides it), pub billboard / write_depth. update also puts the shape's sort position at the anchor.
three.js — the reference's class
- new Portal({ billboard?, writeDepth?, renderOrder?, name? }); this.group.add(rift.object3D); this.shapes.push(...rift.shapes) (both needed). Each frame: rift.setPlacement(anchor, along, up); rift.update(params) (a module-scope object, keys as the reference; missing keys read as DEFAULTS; colours as hex strings or THREE.Color). rift.visible = bool; .mesh, .material; dispose().
Seen in pictures against the reference: the placed slit (voidrift, seam 0.92, tilt 0.16, in the floor plane) at every stage — the tear, the stars and nebula, the rim and cracks, the close and the hairline: matches. billboard + writeDepth were smoke-tested in both engines (a camera-facing ellipse; only the solid hole draws, as the reference's discard makes it), not against the reference.
- Native: a Distortion LENS at the same anchor doesn't bend the portal (Refract bends only the opaque scene), so voidrift's rift stays whole where the reference and three.js pull its far half away at the line where the floor crosses the lens plane.
- As a disc (astralgate: radius_x = radius_y, seam 0, set_placement(anchor, side, up × side)): the centre-unzip tear, rim, cracks and starfield match the reference in both engines, no change needed. A LENS at the anchor changes the look a lot in three.js (pinched tear), which native can't do.
- The reference applies the global glow twice for voidrift (in the spell and in the shader); the port keeps that.

### CPU-posed lit rocks (tectonic's rubble)
- Native: rebuild one flat mesh of the posed blocks each frame and draw it with an own-vertex lit shader using `flat_normal` (materials/tectonic_rubble.wesl, opaque, shadows on). Leave that shape's transform at identity: shadows are drawn with the mesh's transform. three.js: the reference's InstancedMesh with MeshStandardMaterial in `this.lifted`.
- Setting `shape.transform.translation` for sorting is safe on unlit, non-shadow own-vertex shapes (shapes carry `NoFrustumCulling`).
- `pass` is a WGSL reserved word: a uniform `pass` is fine (read as `u_pass()`), a local variable can't use the name.

### Instances posed on the CPU each frame (soulchain's links, sanguinepact's beads)
- Pass each instance's axes and position in fx1–fx3 (position in .w). Natively merge the instances with those values copied to every vertex; in three.js use InstancedBufferAttributes. One .wesl serves both engines and both get shadows.
- A reference `instanceCount`: natively build the mesh once and hide indices at or past the count in the shader. Set `shape.transform.translation` to the effect's centre so it sorts against other see-through shapes.
- VolumeHull CYLINDER/MIST (max_steps 40) draws in both engines.

### A lit mesh re-swept on the CPU every frame (vinelash's bark)
Blend, depth writing, front faces only, shadows on; normal and distance along in fx0, place round the section in fx1. Natively `set_mesh` each frame, three.js rewrites its buffers in place. Works in both engines. GroundField WET moving with a contact point (torrent) matches too.

### Patterns from prismlance and photonlattice
- Back-face integration hulls (photon_beam): native `ShapeDesc.inside`, three.js `depthTest: false` with `material.side = BackSide`; the integral stops at the scene's depth.
- Instanced ribbons natively: one mesh holding every instance, extra ones dropped in the shader by index (prism_fan).
- A body placed by a model matrix: its own `@vertex` with centre, rotation axes and scale as uniforms (prism).

### Two draws sharing one vertex function (volley, lightning)
One .wesl with a `u_pass()` branch and per-pass uniform values. This avoids a library file and a `load_shader_library!` line. Particles' swirl mode (`swirl: true`, swirl, swirl_expand, born on a radius shell) was first used in arcanevolley and matches in all three.

### LensFlare (vfx/lens_flare.rs, .ts, lens_flare.wesl) — example: abilities/lumen/solarlens
One shape, additive, no depth test, render order 3000 (native `depth_always`, `depth_bias` 3000). It belongs to the camera: quads placed in NDC by the shader (sizes are fractions of the frame height; streak length a fraction of the width). Instance 0 is the core with starburst and halo, 1 the streak, 2 the iris ring, 3+ the ghosts (fx0 = role, slot). Occlusion: a golden-angle disc of `occTaps` taps of radius `occRadius` round the source's pixel, each `clamp((sceneZ − sourceZ)/occFade)`, averaged, mixed in by `occlusion`; per fragment (see 2f).
Native
- In new(fx): LensFlare::new(fx, LensFlareOptions { ghosts: 8, name: Some("SolarLens".into()), ..default() }) (defaults 8, 3000.0, None).
- Each frame: flare.set_anchor(p) / set_anchor_xyz (cast space), flare.update(fx, &LensFlareParams { intensity, occ_radius, ghosts, .., ..default() }) (snake_case of the reference's keys; defaults its DEFAULTS; colours linear Vec3), flare.set_visible(fx, b). Also anchor(), shape(), draw_calls(), visible(), dispose(fx), pub capacity, FlareRole, MAX_FLARE_GHOSTS. Ghosts past `ghosts` collapse in the shader.
three.js — the reference's class
- new LensFlare({ ghosts, renderOrder, name }); this.group.add(flare.object3D); this.shapes.push(...flare.shapes) (both needed). setAnchor / setAnchorXYZ / anchor(out), update(p) with a module-scope lensFlareParams(), flare.visible = b, dispose().
- `wesl.ts` gained `ShapeOptions.depthLookups` (opt-in): the depth texture is passed to every function that calls `scene_view_z`, so `scene_view_z(frag)` reads the pixel it's given, not the fragment's own. Its WGSL type (multisampled under antialiasing, compatibility stand-in) and reversed depth are resolved at material build. Not available to lit shapes (it throws). Shapes without it build as before.
Seen in pictures (solarlens, wide and close-ups): core, spikes, halo, streak, chromatic ring and ghost train match the reference in both engines. Reference quirks kept: the starburst is clipped by its square quad, and ghosts read as rounded squares. Occlusion verified by sinking the anchor under the floor (native: gone; three.js: about 1/7, only the tap reaching past the depth edge).

### Mirror (vfx/mirror.rs, .ts, mirror.wesl) — examples: abilities/frost/blackice (floor sheet, single-sided), abilities/lumen/refractcascade (4 double-sided panes)
One quad built in the shader from an anchor, two axes and a size (cast space), blend Blend (the reference's NormalBlending), depth test on, depth write per option. There is no second scene pass: each fragment works out the mirrored camera (the real camera's axes reflected about the plane) and turns every lookup the reference makes in its reflection picture (ripple shift, each of the jittered, normal-stretched blur taps) into that camera's ray through the same picture point, then reads env_reflect along it. Ripple, blur kernel, fresnel, tint, base colour and the silhouette (corner, edge fade, discard) are the reference's maths.
Native
- In new(fx): Mirror::new(fx, MirrorOptions { resolution: 384.0, render_order: 4.0, double_sided: false, depth_write: false, name: "blackice.sheet".into() }) (defaults 384, 4, true, false, "Mirror").
- Each frame: m.set_placement(anchor, normal, along) (along made square to normal; fallback axes as the reference); m.update(fx, &MirrorParams { width, height, roughness, ..default() }) (snake_case of the reference's keys; defaults its DEFAULTS; colours linear Vec3); m.set_visible(fx, opacity > 0.02). on_destroy: set_visible(fx, false).
- Also: shape(), draw_calls(), resolution(), visible(), dispose(fx), pub priority / double_sided / last_calls / last_triangles, mirror_params(), mirror_budget() -> MirrorBudget, set_mirror_budget(n). update puts the shape's sort position at the anchor; depth_bias = render_order.
three.js — the reference's class
- new Mirror({ resolution?, renderOrder?, doubleSided?, depthWrite?, name? }); this.group.add(m.object3D); this.shapes.push(...m.shapes) (both needed). Each frame: setPlacement(anchor, normal, along); update(params) (missing keys read as DEFAULTS; colours hex or THREE.Color); m.visible = bool. Also mirrorParams(), mirrorBudget, setMirrorBudget(n), .mesh, .material, .resolution, .drawCalls, dispose().
Differences: see 2f. Also no uv edge clamp (the sky has no edge), no layer/reflectLayer options, and the blur jitter hash takes top-left pixel coordinates (same statistics, different pattern).
Seen in pictures against the reference: the blackice floor sheet (dark disc under the crust; ours slightly greyer at grazing angles) and the refractcascade panes (placement, roll, grow-in, edge fade and corner match; native panes lighter grey than three.js and the reference because of the arena's ambient).

### LightShaft (vfx/light_shaft.rs, .ts, light_shaft.wesl) — example: abilities/lumen/godspear (LINE rank, 7 shafts, leaning with the sun)
One Add shape for every shaft: a capped tapered hull per shaft, only a bound, drawn from its back faces with no depth test. Each pixel integrates the lit cone along the view ray (gaussian across, axial curve, extinction, gobo canopy, optional mote lattice) and stops at the scene's depth, feathered over `contact`, times Henyey-Greenstein of the view ray against the shaft axis (`anisotropy`). The floor band ("pool") comes from the same integral where the ray ends near the foot plane. A shaft's only state is 4 dice and its index. The light travels along -up. The dice stream is bit-exact with the reference's `diceStream` (unit-tested).
Native
- In new(fx): LightShaft::new(fx, LightShaftOptions { capacity: 8, layout: ShaftLayout::Line, sides: 12, max_steps: 48, render_order: 10.0, name: Some(..) }) (defaults 6, Single, 14, 48, 10.0, None). Starts hidden.
- on_spawn: reset(fx), then roll(fx, Some(seed)) (None draws fx.rand() * 100).
- Each frame: set_placement(anchor_cast_space, along, up), then update(fx, &LightShaftParams { layout, count, spacing, sweep, sweep_width, fade, .., ..default() }) (snake_case of the reference's keys, defaults lightShaftParams(), colours linear Vec3). update sets visibility (count > 0 and fade > 0.0005) and the sort position.
- Mirrors: foot_point(i, Some(&p)), mouth_point(i, Some(&p)), irradiance_at(point, Some(&p)) (0..1), cast space. Also instance_count(), draw_calls(), capacity(), layout()/set_layout(fx, l), visible()/set_visible(fx, b), shape(), dispose(fx). on_destroy: reset(fx).
three.js — the reference's class
- new LightShaft(this.group, { capacity, layout: ShaftLayout.LINE, sides, maxSteps, renderOrder, name }); adds itself to the parent and sets its own floor height (no shapes.push). Module-scope `const p = lightShaftParams()`; roll(seed), reset(), setPlacement(anchor, along, up), update(p), footPoint(i, p, out), mouthPoint(i, p, out), irradianceAt(point, p), .layout, .visible, instanceCount, drawCalls, object3D, dispose().
Differences: uSceneDepth became scene_view_z (native: the opaque prepass only); MAX_STEPS is a uniform capped at 256; the dither uses WGSL fragment coordinates (y down); no `layer` option.
Seen in pictures against the reference (godspear: LINE, sweep window, flood, retract, gobo, pool band, anisotropy end-on): matches in both engines; with the reference's sun forced in (azimuth 2.95, elevation 0.6) lean, cone shape, pool ellipses and sweep line up. SINGLE, RING, SCATTER and mote > 0 are compile-checked only. The CPU mirror leaves the gobo out on purpose (fixed across the shaft in the reference).

### Shared helpers
- Prefixed settings (the reference's prefixedBlock.js): three.js vfx/prefixed.ts (num, str, prefixed, buildKeys, buildDefaults, auditBlock). Native pattern: a Block struct plus a macro like hull_block! (vfx/volume_hull.rs): copy the pattern.
- Shader variants (the reference's #if DEFINE blocks): `//#if NAME` ... `//#else` ... `//#endif` lines in the .wesl resolved before use, with pick_blocks(source, names) in vfx/ground_field.rs and pickBlocks from vfx/ground_field.ts.

### SceneHooks (vfx/scene_hooks.rs, .ts; shader library vfx/hook_fields.wesl; quads in vfx/quads) — examples: abilities/void/silence, abilities/lumen/dawnbreak
A spell borrows a hook, writes to it every frame, and gives it back. Newest borrower drives; a hook with no write for 8 frames is taken back with one warning. Points are cast space (floor at 0). Every setter also holds the lease; call hold() on a frame with nothing to say.
Native:
  new():       self.owner = fx.hooks.owner();
  on_spawn():  self.tok = Some(fx.hooks.acquire(Hook::KeyLight, self.owner, fx.floor));
               let owner = self.owner; c.borrow(move |fx| { fx.hooks.reclaim(owner); });
  each frame:  fx.hooks.key_light(tok).aim(az, el).tint(rgb).brightness(4.0).blend(w);
  on_destroy:  fx.hooks.reclaim(self.owner);
three.js:
  onSpawn():   this.tok = this.borrow(sceneHooks.acquire(Hook.KEY_LIGHT, this));
  each frame:  this.tok.aim(az, el).tint(colour).brightness(4).blend(w);
  onDestroy(): sceneHooks.reclaim(this);   // or this.tok.release()
Imports: `use crate::vfx::scene_hooks::{Hook, HookToken};` / `import { Hook, sceneHooks } from "../../vfx/scene_hooks";`
Hook by hook (what each became here: the pack never changes the game's own materials or sun):
- KeyLight / KEY_LIGHT: aim(azimuth, elevation), tint, brightness (reference stage sun is 2.6), blend. Relights the picture of the game's stage with a screen-wide shape (not the sky; shadows do not move). A shape that shades by the sun itself can follow it: native fx.hooks.key_uniforms(), three.js ...keyLightUniforms(), then key_light_dir(own, u_key_dir()) and key_light_color(own, u_key_color()) in the shader. fx.hooks.sun_direction() / sceneHooks.sunDirection(out).
- Grade / GRADE: saturate, temper, raise, darken, blend, with the reference's numbers unchanged. Grades the stage picture only, not effects drawn after it.
- Age / AGE: at, field(radius, edge, amount, inner), wear(rust, dust, moss, pit, bleach), scale(metres), colours. Draws a lit sheet over the floor. CPU read: age_at(x, z) / ageAt(x, z).
- sun_direction(): natively it used to be read from the game only while a hook was active, so spells hanging things off the sun used the reference stage's default sun otherwise. Fixed 2026-12-09 in `draw_hooks` (the read moved above the early return); umbralspears' native shadow band changed with it and now matches three.js.
- Hole / HOLE: at_point(p) / atPoint(p), size(radius, squash), blend. An opaque background-coloured sphere.
- Gravity / GRAVITY: at, well(radius, edge), scale(inside, outside). Numbers only. CPU: fx.hooks.gravity_at(p, floor) / sceneHooks.gravityAt(x, y, z). Shader: gravity_scale_at(world, u_gravity_well(), u_gravity_mix()).
- Disrupt / DISRUPT: at, region(radius, edge), power(drain, fracture, dim), shard_size(px) / shardSize(px). Numbers only. CPU: disrupt_at(p, floor) / disruptAt(x, y, z). Shader: vertex disrupt_at(world, u_disrupt_region(), u_disrupt_power()), fragment disrupt_shade(colour, alpha, k, in.clip.xy, u_disrupt_power(), u_disrupt_shard()) (returns rgb + alpha). Not exercised by a shape yet.
Shader library: import from `z3d_pack_spellbook::vfx::hook_fields::{...}`. Natively give the shape's uniform struct the fields from fx.hooks.disrupt_uniforms() / gravity_uniforms() / key_uniforms() each frame. In three.js pass includes: [hookFieldsWesl] and spread ...disruptUniforms() / ...gravityUniforms() / ...keyLightUniforms() into the shape's uniforms once. World positions in these functions are cast space plus the floor height.
- Disrupt is now read by: GroundField (all modes), Swarm, Tube, FilamentPaths, materials/ice, materials/mycelium_seep (own fields); GrowthField materials only behind its switch (off, as the reference). Shown in pictures against the reference: ice, cyclone, stonespine (growth stays whole); mycelium + Spellbreak looks the same in all three but the Spellbreak's own debris hides most of the lane.
A spell that reads gravity_at / disrupt_at / age_at straight after writing may call fx.hooks.apply() / sceneHooks.apply() itself, as the reference's Entropy does.
First real users: Age = entropy (sheet, age_at gating, hollow inner cut and the floor coming back on release match the reference), Disrupt = spellbreak (writes the region every frame; still no shape reads it, so nothing shows), Grade + KeyLight together = eclipse. The grade reaches the stage, every particle system, every Shell and eclipse's umbra (fixed 2026-12-10: hook_fields.wesl's grade_picture / grade_light, fed natively by fx.hooks.grade_uniforms() and in three.js by gradeUniforms(); native draw_particles runs after draw_hooks). Other shapes stay ungraded; a new shape can opt in the same way.
Quads: vfx/quads (ground quad, upright quad; native also ground_quad_placed / upright_quad_placed for shapes without their own vertex stage).
The reference script's CAM/AT options work in the `~/spellwork` copy (fixed 2026-12-09: it wraps `app.rig.update` to place the camera each frame). The copy in Appendix C below doesn't have that yet.


### Swarm (vfx/swarm.rs, .ts, swarm.wesl) — example: abilities/arcane/glyphstorm
Native
- In new(fx): Swarm::new(fx, SwarmOptions { capacity: 384, silhouette: Silhouette::Card, additive: true, render_order: 12.0, name: Some("spell.part".into()) }). Silhouette::{Bird, Leaf, Card, Droplet, Mote}; LeadPath::{Point, Line, Orbit}.
- on_spawn: swarm.roll(fx, Some(seed)) (None rolls one). Each frame: swarm.set_basis(c.origin, c.direction, c.side, c.length); swarm.set_colors(a, b, c3, Some(d)); swarm.update(fx, c.age, &SwarmParams { count: 200.0, lead_mode: LeadPath::Line, lead_s: c.u, silhouette: Silhouette::Card, ..default() }) (defaults are the reference's swarmParams(); count, lattice_x/y/z, glyph_strokes are f32). swarm.lead_point() -> Vec3 for a light or an emitter. on_destroy: swarm.reset(fx). Also count(), capacity(), draw_calls(), seed.
three.js — same as the reference, except the parent
- new Swarm(this, { capacity, silhouette: Silhouette.CARD, additive, renderOrder, name }): the first argument is the spell itself (`this`), not `this.group`. Then roll(seed), setBasis(origin, direction, side, length), setColors(a, b, c, d) (colours or "#hex" strings from settings), update(this.age, params) with swarmParams() or a partial, leadPoint(out), reset(), dispose(); count, drawCalls, uniforms.
- The flock runs on the shaders' clock, not on `now`.
- LEAF with a LINE lead and `reveal` used for unfurling and for stripping (vinelash): matches the reference.
- LEAF silhouette with the ORBIT lead seen in pictures against the reference (cyclone, both engines): matches, no change needed.
- Disruption (Spellbreak): the flock reads the scene hooks' disruption field by itself (filled in update). Seen against the reference with cyclone's leaves under a Spellbreak: matches.
- A shape that mirrors the flock's path (materials/ember_trail, abilities/flame/emberflock): natively swarm.path() -> SwarmPath (the path numbers update last gave the shader, under its names; EmberTrailU::set_path takes it) and swarm.seeds() -> &[f32] (slot by slot; rebuild your mesh after roll). three.js: copy the path uniforms from swarm.uniforms each frame (copyFlockPath) and the seeds from swarm.geometry's fx0 attribute (x of each vec4). BIRD silhouette with a LINE lead seen in pictures against the reference (emberflock, both engines): matches, no change needed.

### Colony (vfx/colony.rs, .ts; shaders colony.wesl (library), colony_strand/film/lattice/shell.wesl; ColonySwarm's shader is swarm.wesl) — example: abilities/hive/carapace (PlateShell)
three.js keeps the reference's classes, params functions and methods (ColonyShape, COLONY_SHAPE_NAMES, ColonySwarm + colonySwarmParams, WebGraph + webGraphParams, LatticeGrowth + latticeGrowthParams, PlateShell + plateShellParams); the one change: every constructor takes the spell (`this`) where the reference took `this.group`. Colours in params are "#hex" strings or THREE.Color. dispose() each in the spell's dispose().
Native: one struct each, made in new(fx); colours in params are Vec3 (settings give them); params structs have the reference's defaults (..default()).
- ColonySwarm::new(fx, SwarmOptions {..}); it derefs to Swarm (set_basis, set_colors, roll, reset, lead_point, count). update(fx, c.age, &ColonySwarmParams { swarm: SwarmParams {..}, shape_a: ColonyShape::Fist, shape_b: ColonyShape::Ring, shape_blend, condense, shape_width/height/depth, shape_forward/side/up, shape_spin, shape_fill, shape_steps, shape_slack, shape_rough, wave_amp, wave_length, wave_speed, wave_along, cling, floor_y, crawl_height, ..default() }); shape_centre() -> Vec3. ColonyShape::from_index(f32) for a setting's number. three.js: colony.update(this.age, { ...swarm keys, shapeA: ColonyShape.FIST, condense, ... }), shapeCentre(out).
- WebGraph::new(fx, WebGraphOptions { max_rings: 8, max_spokes: 16, samples: 12, film_subdiv: 2, additive: false, render_order: 11.0, name: None }); on_spawn: web.roll(fx, Some(seed)); each frame: web.set_placement(hub, normal, Some(up) or None); web.update(fx, c.age, &WebGraphParams { rings, spokes, radius, grow, ..default() }); web.node_point(ring, spoke, &params) -> Vec3 (ring -1.0 is the hub; f32 arguments); count() (strands), faces(); reset(fx). three.js: setPlacement(anchor, normal, up?), update(now, params), nodePoint(ring, spoke, params, out).
- LatticeGrowth::new(fx, LatticeGrowthOptions { capacity: 192, sides: 6, wall: 0.24, recess: 0.62, render_order: 2.0, ..default() }); each frame: comb.set_placement(anchor, Some(c.direction)); comb.update(fx, seconds_the_build_has_run, &LatticeGrowthParams { cells, seed, ..default() }); comb.cell_point(index, &params, height) -> Vec3 (height 0 base, 1 rim); count(); reset(fx). three.js: update(now, params), cellPoint(index, params, out, height).
- PlateShell::new(fx, PlateShellOptions { capacity: 96, ..default() }); each frame: shell.set_placement(centre, Some(c.direction)); shell.update(fx, seconds_since_landing, &PlateShellParams { sites, seed, radius_x, radius_y, radius_z, ..default() }); shell.progress(now, &params) -> 0..1; shell.plate_centre(index, &params) -> Vec3; plates(), count(); reset(fx). Keep the last params in the spell (carapace's `params` field) for progress/plate_centre.
- `now` matters for LatticeGrowth and PlateShell (staggered builds); ColonySwarm and WebGraph ignore it.
- No shadows from the comb or the dome in either engine (cast_shadow/receive_shadow options are kept and do nothing).
- Seen in pictures against the reference in the hive spells, both engines, no change needed: LatticeGrowth (hivecolumn); ColonySwarm's FIST -> WALL -> SPEAR morph (locusttide), COLUMN and a squashed BALL with cling (waspfunnel), RING with cling 1 and LeadPath ORBIT (broodburst); WebGraph with node_point for anchors (webline). The shape field's own unit sizes: column radius 0.46 and half height 0.96, ball radius 0.9 (divide by them to size a shape in metres, as waspfunnel does). Natively WebGraph has no getters for max_rings / max_spokes: keep the numbers you gave it.

### ShatterField (vfx/shatter_field.rs, .ts, shatter_field.wesl) — example: abilities/chrono/rewind
A pool of debris thrown in bursts; each fragment flies a closed-form arc from dice, so any clock can be given to update (a bent one flies it back).
- Native: `ShatterField::new(fx, geometry: impl Fn(usize) -> Mesh, ShatterOptions { variants: 2, capacity: 192, additive: false, depth_write: true, scene: false, render_order: 6.0, cast_shadow, receive_shadow, name })` in the spell's new(fx). The mesh for each variant is unit size, centred on its origin; positions and indices are enough (normals are made as three's computeVertexNormals does).
- three.js: `new ShatterField(this, { geometry: (variant) => BufferGeometry, variants, capacity, additive, depthWrite, scene, renderOrder, castShadow, receiveShadow, name })`: the first argument is the spell itself (`this`), not `this.group`.
- on_spawn and on_destroy: `shards.clear(fx)` / `clear()`. On a break: `shards.burst(fx, now, count, along, lateral)` / `burst(now, count, along = 1, lateral = 0)` (native: roll your own dice before the call, e.g. `let lateral = fx.rand_range(..)`, in the reference's order).
- Each frame: `shards.sync(&ShatterLook { color_a: Some(..), color_b, color_edge, color_scene, opacity, glow, rim, rim_power, shade, ambient, fade_start, soft, scene_mix, refract, saturation })` (colours are Option<Vec3>: None keeps the last; `..default()` gives the reference's defaults) then `live = shards.update(fx, now, &ShatterParams { layout: ShatterLayout::Line | Zone, origin: Some(c.origin), direction: Some(c.direction), side: Some(c.side), length, centre, radius, width, spawn_radius, spawn_height, speed, speed_jitter, spread, up_bias, inherit, inherit_scale, gravity, drag, size, size_jitter, shrink, shrink_power, spin, spin_jitter, lifetime, floor, floor_spin, randomness, })`. three.js: `sync(look)`, `update(now, p)` with `p = shatterParams()` filled from settings, `ShatterLayout.LINE / ZONE`.
- three.js: `shatterParams()` starts `origin`, `direction` and `side` as `null`. Assign vectors to them (as the reference does); `.copy()` into them throws.
- `position_of(index, now, &p)` / `positionOf(index, now, p, out)`; `count()` / `count`; `records()` / `records`.
- ShatterLayout lives here (the reference re-exports GrowthField's GrowthLayout; GrowthField isn't ported yet: LINE 0, ZONE 1).
- The scene behind the fragments (the reference's setSceneTexture / uSceneColor, which its own build never had): `scene: true` when the field is made. It's then a refracting shape (premultiplied; no depth write, not additive). Without it sceneMix, refract, saturation and colorScene do nothing, as in the reference build.
- A material of the spell's own (the reference's options.material): native `ShatterField::with_shape(fx, geometry, options, desc)`, three.js `shape: (geometry) => ShapeOptions`; the shader has no @vertex and reads life from uv.x and seed from uv.y. sync() then does nothing.
- A fragment that outlives `lifetime` is retired for good (it won't come back when the clock reverses): keep lifetime longer than the forward leg. Negative age: not drawn.
- No `layer` option. Shadows: cast_shadow/receive_shadow are passed on (native ShapeDesc.shadows, three.js mesh flags); not tried in pictures.
- Drawn in pictures against the reference: LINE (chronofracture: a line laid across the circle) and ZONE (spellbreak). The fragment shapes are fixed when the field is made (no rebuild later): a spell whose reference rebuilds them from live settings (spellbreak's paneSides/paneThickness/paneRagged) cuts them once from its file's settings, as boulder does (`file_settings()`).

### Distortion (vfx/distortion.rs, .ts; shaders distortion.wesl, distortion_edge.wesl) — examples: abilities/aether/slipstream (BLADE/WORLD), resonance (SHOCK/BILLBOARD pockets), abilities/storm/thunderclap (SHOCK BILLBOARD + GROUND)
There is no offset buffer and no post pass: each emitter is a refracting shape that bends the frame behind it itself. Everything else (modes, facings, params, defaults) is the reference's.
Native
- In new(fx): DistortionField::new(fx, DistortionOptions { mode: DistortionMode::{Heat, Lens, Shock, Blade, Refract}, facing: Some(DistortionFacing::{Billboard, Upright, Ground, World}), render_order: 2.0, name: "spell.part".into(), ..default() }). Also `edge: true` (the edge-glow pass), `geometry: Some(mesh)` (a hull; make it with hull_mesh / hull_from_mesh so its normals are where the shader reads them), `double_sided`.
- Each frame: field.set_anchor(p) or set_anchor_xyz(x, y, z); WORLD facing also field.set_basis(along, up); a hull: field.set_transform(Transform) or set_hull(..). Then field.update(fx, &DistortionParams { width, height, strength, radius, window, max_offset, ..., seed, ..default() }) (snake_case of the reference's params; defaults are the reference's) and field.set_visible(fx, bool). on_destroy: set_visible(fx, false).
- Native bends the opaque scene only: additive shapes, particles and decals behind an emitter are not bent (three.js bends everything drawn before it). The depth test is on, so depth_reject < 1 can't show an emitter through a wall.
three.js — the reference's class
- new DistortionField({ mode: DistortionMode.SHOCK, facing: DistortionFacing.BILLBOARD, renderOrder, name, edge?, geometry? }); then this.group.add(field.object3D) and this.shapes.push(...field.shapes) (both needed). Each frame: field.setAnchor(v) / setAnchorXYZ, setBasis(along, up), field.update({ ...params }), field.visible = bool. A hull is placed through field.object3D.position/scale/quaternion. dispose() in the spell's dispose.
- A three.js spell can't name a field `floor` (Ability has one): thunderclap uses `ground`.
LENS at large strength (singularity) matches in three.js after the decode fix (2e+). Natively a shape with its own vertex stage needs `ATTRIBUTE_FX[0]` on its mesh (zeros are fine), or the pipeline is invalid.
Drawn in pictures: BLADE, SHOCK (billboard and ground), and a smoke test of HEAT, LENS and a REFRACT sphere hull. UPRIGHT facing and the edge pass were not looked at.
- REFRACT hulls drawn against the reference in both engines: a sphere (stasisfield) and a hull rewritten every frame with set_hull / the geometry's own attributes (chronofracture's panes). A SHOCK GROUND ring over a blended sheet (entropy's aged floor) or a hull in front of blended panes bends them in three.js as in the reference; natively it bends only the opaque floor under them.

- HEAT with UPRIGHT facing seen in pictures against the reference (sunspear: a column riding a spear, then walked out over a disc): matches; no change needed. three.js bends the spear, embers and disc drawn before it as the reference does; natively only the floor and sky behind it are bent (the known limit).
### Tube (vfx/tube.rs, .ts, tube.wesl) — example: abilities/aether/slipstream (STRAIGHT, prefix thread)
Native
- In new(fx): Tube::new(fx, TubeOptions { path: TubePath::{Straight, Whip, Funnel, Vine, Arc}, prefix: "thread".into(), nodes: 48, sides: 8, render_order: 12.0 }).
- Each frame: tube.sync(fx, &tube_block!(s, thread), &TubeState { origin: Some(a), target: Some(b), side: Some(c.side), progress, fade, width_fade, seed, time, grow, snap_age, ..default() }); tube.set_visible(fx, bool). Queries (after a sync): radius_at(t), point_at(t), tangent_at(t), span(), mouth_radius(), skirt_radius(), tip_point, tip_speed, wave_speed, crack { fired, point, speed, at }.
- tube_block!(s, <prefix>) (in vfx/tube.rs) reads the spell's prefixed settings; arms: thread, jet, funnel, lance, channel, column, lash, vine. Another prefix needs one more arm there (append-only edit, say so in your report). To override a few fields: let mut b = tube_block!(s, jet); b.radius = ...; TubeBlock::defaults(path) gives a path's defaults.
three.js — the reference's class
- new Tube({ path: TubePath.STRAIGHT, prefix: "thread", nodes, sides, renderOrder }); this.group.add(tube.group); this.shapes.push(...tube.shapes). Each frame: tube.sync(settings.<spell>, state, settings.global); tube.visible = bool; radiusAt, pointAt(t, out), tangentAt(t, out), span, mouthRadius, skirtRadius, tipPoint, tipSpeed, waveSpeed, crack. tubeDefaults(prefix, path, overrides), tubeKeys(prefix). dispose().
Only STRAIGHT was drawn in pictures at first; ARC is still untested: a fault there is a bug in the module, fix it there and say so.
- FUNNEL seen in pictures against the reference (cyclone, both engines; radius_at / point_at drive its ribbons, flock, dust and scour): matches, no change needed. STRAIGHT with the block's colours blended per frame (railcoil's cooling): fine natively by editing the TubeBlock before sync, in three.js by lerping shape.u.uColor* after sync.
- FUNNEL again in abilities/hive/waspfunnel (prefix funnel; skirt and mouth flares, radius_at / point_at sizing a ColonySwarm column, a carpet and a pit): matches the reference in both engines, no change needed.
- Disruption (Spellbreak): every path reads the scene hooks' disruption field by itself (filled in sync). Seen against the reference with cyclone's FUNNEL under a Spellbreak: drained and shattered the same in all three.
- STRAIGHT standing vertical with a rising target, collapsing through `fade` and thinning through `width_fade` (runeseal, prefix column): matches.
- VINE seen against the reference in vinelash (prefix vine, 96 × 18), both engines: growth, taper, meander, the recoil spring and overshoot, `tip_speed`, and `point_at` / `radius_at` / `tangent_at` driving a CPU bark sweep, all match. No change needed.
- STRAIGHT again in torrent (prefix jet, target moving every frame, `width_fade` collapsing it): matches.
- FUNNEL inverted (tiny skirt, big mouth flare, prefix `jet`; radius_at / point_at driving a Projectile FALL) seen in geyser against the reference: matches, no change needed.
- WHIP seen in pictures against the reference (abilities/flame/firewhip, prefix lash, 128 nodes x 14 sides): the wind-up loop, the loop running down the lash, the crack (crack.fired polled right after sync; the burst at crack.point) and the fall all match in both engines, same frames; no change needed. The PRESSURE crack ring on top is near-invisible in all three (Shell's unlit rim quirk).

### Shell (vfx/shell.rs, .ts, shell.wesl) — examples: abilities/aether/resonance (RING_TRAIN, prefix chord), abilities/storm/thunderclap (DOME, prefix dome)
Native
- In new(fx): Shell::new(fx, ShellOptions { mode: ShellMode::{Dome, Cone, RingTrain, Sundisc, Pressure}, prefix: "dome".into(), nodes: 40, sides: 56, ..default() }) (RingTrain/Sundisc use rings, segments instead of nodes, sides; render_order default 14).
- Each frame: shell.sync(fx, &shell_block!(s, dome), &ShellState { origin: Some(p), axis: Some(Vec3::Y), side: Some(c.side), span: 0.0 /* 0: the block's */, t, fade, seed, ..default() }); shell.set_visible(fx, bool). Queries (after a sync): radius(), span(), instance_count(), standing_at(s), node_spacing(), node_count(), node_position(i), resonant_spacing(n).
- shell_block!(s, <prefix>) (in vfx/shell.rs); arms: chord, dome, disc, bell, wave, crack, orb, shock, glass, ring. Another prefix needs one more arm (append-only, say so). Overlay a few fields: let mut b = shell_block!(s, chord); b.spacing = ...; (resonance does this where the reference used Object.create(settings)).
three.js — the reference's class
- new Shell({ mode: ShellMode.DOME, prefix: "dome", nodes, sides, rings, segments, renderOrder }); this.group.add(shell.group); this.shapes.push(...shell.shapes). Each frame: shell.sync(settings.<spell>, state, settings.global); shell.visible = bool; same queries in camelCase (nodePosition(i, out)). shellDefaults(prefix, mode, overrides), shellKeys(prefix). dispose().
- The reference's fresnel rim never lights (its shader declares vViewDir and never writes it), so rim / rimPower do nothing there and a PRESSURE shell is almost invisible. The port keeps that; `view_rim: true` / `viewRim: true` in the options turns the real rim on if a spell looks wrong without it (say so in your report).
- A ring train's ring positions depend on the absolute clock, so two pictures at the same cast time can show the rings in different places.
Drawn in pictures: RING_TRAIN and DOME. CONE, SUNDISC and PRESSURE compile and are untested.
- SUNDISC with a non-vertical axis (solarlens, prefix disc, segments 96, render order 12; axis = element-to-spot line, span = the drop): matches. GroundField POCK with 64 marks (solarlens' char pits) matches too.
- DOME with prefix `ring` and an end radius overlaid (tectonic: native `radius_end = zoneRadius × ringReach`, three.js `Object.create(settings.tectonic)` + shellDefaults) and DOME with prefix `bell` (bubblecage) seen against the reference in both engines: match.
- SUNDISC (eclipse, prefix disc) and a DOME with the block's radii overlaid (spellbreak, prefix glass: `let mut b = shell_block!(s, glass); b.radius = ..; b.radius_end = ..;`) were drawn against the reference in both engines and match. CONE and PRESSURE are still untested.
- PRESSURE squashed flat (runeseal, prefix wave: wave_height 0.22, span 2 × the seal radius, t = the discharge share) matches with view_rim off.
- PRESSURE seen in pictures against the reference (balllightning's orb and its discharge, both engines): matches with view_rim off; no change needed.

### FilamentPaths (vfx/filament_paths.rs, .ts, .wesl) — examples: abilities/storm/sheetlightning (CRACK), stormwall (LINE/MEANDER), chainarc (CHAIN)
- Native: in new(fx): FilamentPaths::new(fx, FilamentOptions { samples: 72, capacity: 48, render_order: 11.0 }). Each frame:
  - Per role: paths.role(i), then chain set_count(n), style(kink, width, dim, ground_damp), ends(fade_start, fade_end, taper_start, taper_end), draw(progress, tip_length, floor_y, tip_glow), and one shape: line / helix / orbit / meander / rim / chain / link / spiral_in / crack (the reference's argument order). retire() switches a role off.
  - For chain/link shapes: set_node_count, set_node, node_point(role, i).
  - Last: paths.sync(fx, &FilamentLook { .. }, fade, seed).
  - On destroy: paths.clear(fx). Also set_visible(fx, bool), live_count(), draw_calls(), capacity().
- three.js: new FilamentPaths(parent, { samples, capacity, renderOrder }) in createShaders. Same per-role chain through role(i) (with a count setter), const look = filamentLook(), sync(look, fade, seed) each frame, clear() on destroy, dispose(). It sets its own floor; no shapes.push needed.
- HELIX, ORBIT, RIM, LINK and SPIRAL_IN are ported but were not seen in a picture yet: compare with the reference when your spell uses one.
- Seen in pictures against the reference, both engines, no change needed: ORBIT and RIM (balllightning), HELIX (railcoil), SPIRAL_IN (cyclone). LINK is still unseen.
- style()'s third argument (dim) is the role's alpha: 0 draws nothing. The reference's Skyfracture passes 0 for both of its cracks, so its fractures are never drawn; the port keeps that.
- Seen again (sanguinepact, soulchain): RIM with groundDamp 0.3 plus ORBIT, LINE with ends(0,1,0,1), LINK with taut 0 and a CPU mirror of the catenary that the links follow exactly, CRACK as a short fray role: match.
- LINK seen in pictures against the reference (abilities/hive/webline's guy lines from WebGraph rim nodes to the floor, both engines): matches, no change needed.
- Disruption (Spellbreak): the paths read the scene hooks' disruption field by themselves (filled in sync). chainarc + Spellbreak: wired and drawn, but its arcs are too thin at the shot distance to judge the shards.

### ArcNetwork (vfx/arc_network.rs, .ts; draws through FilamentPaths) — example: abilities/storm/chainarc
- Native: ArcNetwork::new(fx, ArcNetworkOptions { paths: Some(paths) or None, role: 0, samples: 96, capacity: 24, render_order: 11.0 }). On spawn: set net.from and net.to, then net.reset(seed). Each frame: for index in net.update(fx, dt, &params, fade) { ... } handles the nodes that just fired (net.node_point(index)). If the spell shares the paths, sync its other roles next, then net.paths.sync(fx, &params.look, fade, seed). ArcNetworkParams::default() holds the reference defaults. progress(), arrived(), fired_count(), node_count(), segments(); reseed(seed). On destroy: clear(fx).
- three.js: new ArcNetwork(parent, { paths?, role?, samples?, capacity?, renderOrder? }), const p = arcNetworkParams(), set net.from/net.to, net.onNode = (index, position, count) => { ... }, net.reset(seed), then net.update(dt, p, fade) each frame. Same getters as the reference, plus nodePoint(i, out), clear(), dispose().
- To make a cast arrive when the last node lights, override advance and set the cast's u from net.progress() (see chainarc).

### Projectile (vfx/projectile.rs, .ts, projectile.wesl) — examples: abilities/arcane/starfall (FALL, trails, own shader), abilities/blood/hemolance (VOLLEY/RIPPLE, no trail), abilities/stone/boulder (ROLL, lit rock, shapeKey), abilities/stone/sinkhole (FALL into a zone below the floor)
Native
- In new(fx): Projectile::new(fx, body: ShapeDesc, ProjectileOptions { capacity: 48, trail: true, trail_nodes: 28, trail_additive: true, render_order: 2.0, cast_shadow: false, name: None }). `body` is the spell's own shape for the bodies, made with shape_desc::<YourU>("spell.bodies", unit_mesh, "abilities/<school>/<spell>.wesl", include_str!(..), blend, true) (own @vertex = true). Its mesh is the unit body (positions are enough; indexed or not).
- The body shader's vertex inputs (bodies arrive already placed, one merged mesh rebuilt each frame): @location(0) position = the vertex in cast space (add floor_height()), @location(1) uv, @location(2) = (vertex on the unit body xyz, the body's seed), @location(3) = (its normal in the world xyz, flight tau 0..1), @location(4) = (birth flash, radius, index, seconds since landing). See abilities/arcane/starfall.wesl; a lit body: abilities/stone/boulder.wesl.
- On spawn: roll(fx, Some(seed)) (reset(fx) first if the cast reuses it). Each frame: set_basis(c.origin, c.direction, c.side, c.length); update(fx, now, &ProjectileParams { mode: FlightMode::{Line, Arc, Roll, Fall, Homing, Lissajous, Volley}, stagger: Stagger::{Auto, None, Ripple, Hash}, count: n as f32, ..default() }) (every reference key in snake_case; defaults are the reference's). Then: for k in 0..p.arrival_count() { let index = p.arrivals[k]; ... } for the bodies that landed this frame; p.contact / p.contact_load (ROLL); count(), live_trails(), slot_position(slot), land_point(index), point_at(index, tau), heading_at(index, tau), dice[index]. On destroy: reset(fx).
- Body uniforms: YourU { .. }.set(fx.shapes.get_mut(p.body())). Trail look: p.trail_uniforms() (a TrailU; update() fills the flight fields) and set_trail_colors(a, b, c, Some(d)); width/opacity/span/burn etc. come from the params' trail_* keys. A trail_width or trail_opacity of 0 hides the trails.
- A shape that follows settings: p.sync_geometry(&key, || mesh) before update (rebuilds only when the key changes). Spell settings are not there in new(fx): boulder reads its own .spell.toml for the first mesh.
three.js — the reference's class, with two changes
- new Projectile(this, { capacity, geometry (BufferGeometry or factory), shapeKey, trail, trailNodes, trailAdditive, renderOrder, castShadow, name, and ONE of: shape: (geometry) => ShapeOptions (a .wesl of the spell's own with the vertex inputs above as fx0/fx1/fx2; uniforms through projectile.shape!.u), or material: a plain three.js material (boulder's MeshStandardMaterial) }). The first argument is the spell (`this`), not this.group. `layer` is accepted and unused.
- Then as the reference: roll(seed), setBasis, update(now, params) with projectileParams(), arrivals / arrivalCount, contact, contactLoad, count, liveTrails, slotPosition(slot, out), landPoint(index, out), pointAt(index, tau, out), headingAt(index, tau, out), trailUniforms.uX.value, setTrailColors, syncGeometry(), reset(), dispose().
- The bodies are one merged mesh placed on the CPU (not an InstancedMesh), so there is no aSeed/aFlight/aFlash attribute: read them from fx0.w, fx1.w, fx2.x.
Drawn in pictures: FALL with HASH stagger and trails (starfall), VOLLEY with RIPPLE (hemolance), ROLL (boulder). LINE, ARC, HOMING and LISSAJOUS, the AUTO stagger, linger/sink and a non-additive trail compile and were not seen in a picture: compare with the reference when your spell uses one.
splatterbrand: ARC with Stagger NONE, per-body dice written every frame (radius 1 / size_jitter 1, speed_jitter 1), linger/sink and a non-additive (Blend) trail compared with the reference's code and seen in pictures in both engines: flight, trails and landings match; no change needed.
sunspear: ARC, Stagger NONE, one stretched aligned body (stretch 5.2, align 0.96) on a clock that runs past tau 1 to burn the additive trail off: compared with the reference's code and seen in pictures in both engines, matches; no change needed. Note: the module hands the body shader the true normal (through the inverse scale); a reference material that turns its normal by mat3(instanceMatrix) gets a normal leaned towards the long axis. Sunspear rebuilds that in its own shader from the body's axis (dice + heading_at) and stretch.
magma: ARC with HASH stagger, linger/sink, a lumpy asteroid body and shapeKey; geyser: FALL with skyBack 0 and ballistics worked out in the spell. Both seen in pictures against the reference in both engines: match.
hail: FALL with HASH stagger and landInZone, a lateral weave (weaveSide/weaveTurns/weaveDecay) on bodies and trails, stretch 2.2 / align 0.94 / spin, linger 0 / sink 0, additive trails, 30 bodies: compared with the reference's code and seen in pictures in both engines, matches; no change needed. The leaned normal (as sunspear's note) is rebuilt in materials/hail.wesl from the mean fall heading and a stretch uniform, since 30 bodies share one shader.

### GrowthField (vfx/growth_field.rs, .ts, .wesl library) — examples: abilities/void/umbralspears, abilities/blood/bonecage (materials/bone_rib), abilities/void/unmake
Shader (one .wesl of the spell's or material's own): vertex inputs `@location(2) a`, `@location(3) q`, `@location(4) b`, `@location(5) l` (+ `@location(6) n` if the geometry brings normals, `@location(7) e` for extra). Import from `z3d_pack_spellbook::vfx::growth_field::{grow_place, grow_normal, grow_front, grow_disrupt}`. Place with `grow_place(v.l.xyz, v.a, v.q, v.b)` and add `floor_height()`. Never read `position` (unit shape in three.js, already-placed vertex natively). `v.a.w` = seed, `v.b.z` = birth flash 1..0. Native opaque fields: `o.clip = view.clip_from_world * vec4(grow_front(o.world, view.world_position), 1.0)`.
Native: in new(fx): GrowthField::new(fx, GrowthOptions { variants: 3, capacity: N, render_order: 2.0, cast_shadow, receive_shadow, ..GrowthOptions::new(Box::new(geometry_fn), shape_desc, &shape_numbers) }) where geometry_fn(variant, &[f32]) -> GrowthGeometry (unit shape: footprint within 0.5 of the axis at y=0, tip at y=1; GrowthGeometry::from_triangles(..), .with_smooth_normals(), or indexed). on_spawn: field.plant(fx, count, cluster_share). Every frame: set the uniforms on fx.shapes.get_mut(field.shape()), field.sync_geometry(&numbers), field.trigger_up_to(age, u, stagger, front_bias, include_cluster) (or trigger_radial), field.update(fx, age, &GrowthParams { .. }, retract), then for b in field.take_breaches(). on_destroy: field.clear(fx). growth_params() = the reference's parameter set.
three.js: new GrowthField(this.group, { geometry: (variant, shape) => BufferGeometry, material: { name, source, blend, lit, doubleSided, uniforms }, shape, variants, capacity, renderOrder, castShadow, receiveShadow }), field.onBreach = (index, position, radius, height) => .., plant, syncGeometry, triggerUpTo / triggerRadial, update(age, params, retract), clear, dispose; numbers through field.u.uFoo.value.
Native draws a see-through, two-sided, depth-writing shape in one pass in triangle order; three.js draws back faces first, then front. A self-overlapping mesh (a curled sheet) stripes natively unless its geometry lists the underside triangles first (rime's ice_plate_geometry: underside, cut edge, top).
The native field's shape has no transform, so it sorts from the world origin. A spell that layers a field with another see-through shape should set `fx.shapes.get_mut(field.shape()).transform.translation` to where the field stands (bloomburst does). Doing this inside the module would fix it for every spell.
A clipped base in the air (astralgate: base_height = the gate's height, a material that discards on the plane's far side, Blend + depth_write, single-sided) works in both engines; the field's shadow ignores the clip.
Extra (not in the reference): set_shadow_scale / shadowScale (1..0) shrinks the cast shadow when a spell dissolves its instances.
Gotchas: shape_desc's last argument means "has its own @vertex", not "lit" (false with an own vertex shader quits the game with a pipeline error). GroundField POCK crater marks must be stamped with the effects' clock (fx.time / frame.uTime.value), not the cast's age. Not exercised yet: SCALE emerge, trigger_all, trigger_index, the extra/fx5 input.
- SCALE emerge on a ZONE layout and the extra input (`@location(7) e`, without normals) are exercised by abilities/hive/broodburst (materials/brood_egg), both engines: fine. Natively a record's erupt time isn't public: `field.emergence_of(i, now - delay, &p) > -1.0` is the reference's `eruptTime >= 0 && now >= eruptTime + delay`. Natively a field's shadows are one switch (cast || receive): a field the reference gives receive-only shadows casts them too unless both are false (broodburst turns both off).
- Disruption is OFF by default, as the reference draws it: the reference's patchGrowthMaterial never hands the disrupt uniforms to the GLSL (they sit in material.userData, which the renderer ignores), so its growth fields stay whole and coloured inside a Spellbreak (seen: stonespine, bonecage). Switch: native `growth_field::set_growth_disrupt(true)`, three.js `growthDisrupt.enabled = true` (read when a material is made: set it before the spells load). A new growth material adds disrupt_region / disrupt_power / disrupt_shard fed by `growth_disrupt_uniforms(fx)` (native) / `...growthDisruptUniforms()` (three.js) and calls grow_disrupt; umbralspears, unmake, petrify, obsidian, stonespine and bone_rib do. Native, switched on: discarded shards of an opaque growth field show black (the depth prepass already wrote them), not the floor behind.
- Placing instances yourself (added for stonespine and petrify, both engines): native field.dice_of(i) -> GrowthDice { yaw, radius_roll, lean_roll, erupt_time }, field.breach(i) -> bool (true once, when it should fire), field.place(fx, &[GrowthPlaced { index, position, rotation, scale: Vec3, birth }]) (the scale's z goes to b.w); three.js field.placeInstance(i, pos, quat, scale, birth), parkInstance(i), commitPlaced(). The per-axis size reaches the shader as (b.x, b.y, b.w). Flat-shaded growth materials with a crown/face test (avalanche's snow_slab): from_triangles(..).with_smooth_normals() gives each corner its face's normal; turn it with grow_turn(q, n * (b.x, b.y, b.x)) as the reference does (instance matrix, not inverse transpose).
- One lance (shatterlance, both engines): LINE + SCALE, `plant(1, 1.0)` and `trigger_index(0.0, 0, 0.0)`, a lit see-through flat-shaded growth material (materials/glacial_lance.wesl uses `flat_normal`, no normals input): matches the reference. A second own-vertex shape with every place worked out in its shader from a per-corner seed (glacial_lance_intake.wesl, FX0 = normal + seed): natively the mesh is rebuilt when the count changes, three.js uses the draw range.

### Dissolve (vfx/dissolve.rs, .ts; dissolve.wesl library, dissolve_heap.wesl) — examples: abilities/void/unmake (VOXEL), abilities/frost/avalanche (the heap, GRANULAR)
Cubes/erosion, shader: import `z3d_pack_spellbook::vfx::dissolve::{Dissolve, dissolve_read, dissolve_resolve, dissolve_vertex, dissolve_normal, dissolve_cut, dissolve_glow}`. `let d = dissolve_read(u_dis(0u), .., u_dis(8u));` Vertex: `let cell = dissolve_resolve(d, rest); let p = dissolve_vertex(d, cell, rest, time());` (rest = object-space position before anything moves it), pass cell.k to the fragment. Fragment: `let edge = dissolve_cut(d, local_rest, world_rest, in.dis_k);` (discards what is gone), then add dissolve_glow(d, in.dis_k, edge) to the emissive in reference units. See abilities/void/unmake.wesl.
Native: field `dis: [Vec4; DISSOLVE_SLOTS]` in the fx_uniforms! struct; every frame dis: dissolve_uniforms(&DissolveParams { progress, seed, cell, .., ..DissolveParams::for_mode(DissolveMode::Voxel, DissolveSpace::Local) }). Make the shape FxBlend::Blend with depth_write = true if cubes drift.
three.js: const box = patchDissolveMaterial(options, { mode, space, uniforms? }) before the shape is made, then every frame syncDissolve(box, params) with params = dissolveParams() filled from settings.
Heap: native DissolveField::new(fx, HeapOptions::default()) in new; roll(fx.rand() * 100.0) on spawn; each frame set_basis(origin, direction, side, length) and update(fx, age, &HeapParams { .. }); front_point(age, &p), crest_height(age, &p); set_colors(HeapColors { .. }); reset(fx) on destroy. three.js: new DissolveField(this.group, { along, across, renderOrder, name }), roll(), setBasis, update(age, params), frontPoint(age, p, out), crestHeight, setColors, reset, dispose. The heap was not compared with the reference yet (avalanche's job). EROSION mode and WORLD space: compiled only.
- Heap compared with the reference in avalanche (both engines, wide shots 0.5-4.5 s and close-ups): lobe train, front, crest, bed, toe, edges, settle/sink in the fade and the CPU front_point/crest_height all match; no change needed. HeapOptions { along: 96, across: 44, render_order: 3.0, name } as avalanche uses it.

### Checking pictures
When several test games run at once, a picture can come from another game if two runs collide on a port (the scripts retry, but look): always check that the picture shows the spell you meant. With RECAST, the wait must be at least the spell's whole lifetime or two casts overlap.

### Reference quirks kept on purpose
- skyfracture: the reference calls style(1, 1, 0, 0) / style(1, 1, 0, 1) on its two cracks; the third argument is the role's alpha, so neither fracture line is ever drawn in the reference. The port keeps the 0 (skyfracture.rs lines ~159 and ~196, skyfracture.ts ~217 and ~250; 0 -> 1 draws them, tested identical in both engines).
- Shell: the rim is never lit in the reference; view_rim / viewRim turns the real rim on.
- GrowthField: no Spellbreak disruption on growth materials (the reference never passes the uniforms to its patched shaders); the port has a default-off switch, see the GrowthField section.
- broodburst (BroodEggMaterial): the branch for the inside of an opened husk (`!gl_FrontFacing`: colorInterior, interiorGlow) never runs in the reference: three.js draws a see-through double-sided material in two passes and flips the winding for the back faces, so both passes are front-facing. The port shades the inside as the shell, as the reference draws it; the two settings do nothing. Also kept: a husk past huskAt is invisible but still writes depth, so it cuts a dark hole into the slick and the crawlers behind it (same in all three).
- `dissolve_mask`'s edge term is always 0 in the reference, so prismlance's `prismCrackEdge` / `prismCrackGlow` do nothing (any spell using its burning-edge glow has the same dead term). Kept.
- sawline: the blade's spin turns it about its mesh origin, the bottom of the seated disc, not its hub, so the blade swings round a point at 48 rad/s and dips through the floor in some frames (pictures at nearby times differ: shown in one engine, hidden in the other). Kept in both engines.

### HardSurface (vfx/hard_surface.rs, .ts, hard_surface.wesl) — examples: abilities/forge/anvilfall (one body), gearlock (3 meshes + GearTrain + GrindContact), pistondrive (two materials), quench (plates + bolts, per-part heat)
Machined steel bodies (gear, sawblade, plate, piston, bolt, anvil) with the reference's lit metal: brushed grain, mill scale, pits, edge wear, anisotropic specular, blackbody heat glow. Geometry matches the reference's builders to float precision.
- Shape numbers: native `HardShape::Gear(GearShape { teeth, .., ..default() })` (also Sawblade/Plate/Piston/Bolt/Anvil; each struct's Default is the reference's default, `axis: HardAxis::Y/X/Z`). three.js: `gearShape()`, `plateShape()`, `boltShape()`, ... return a mutable bag; fill it from settings each frame.
- Cache: `ShapeCache::new(slots)`; `cache.get(slot, &shape)` returns an `Arc<HardGeometry>` that is rebuilt only when a number changed (three.js `cache.get(slot, HardShape.PLATE, bag)` returns a BufferGeometry). Call it every frame and hand the result to the mesh; setting the same geometry again is free.
- Material: native `HardSurfaceMaterial::new(flat_shading)` in new, every frame `metal.sync(&HardSurfaceParams { .. })` (every field from the spell's block; `brush: BrushMode::from_index(s.brush)`; `heat: 0.0` when each body carries its own heat). three.js `createHardSurfaceMaterial({ environment: this.ctx.environment })`, `const p = hardSurfaceParams()`, fill, `syncHardSurfaceMaterial(material, p)`.
- Bodies: native `HardMesh::new(fx, HardMeshOptions { name, capacity, cast_shadow })` (shadow casting is fixed at creation: pistondrive keeps a shadowed and an unshadowed pair to honour a toggle), then each frame `mesh.set_geometry(&geo)`, `set_matrix_at(i, Transform)` (three.js Euler XYZ = `Quat::from_euler(EulerRot::XYZ, x, y, z)`), `set_heat_at(i, 0..1)`, `mesh.count = n; mesh.visible = ..;` and finally `mesh.update(fx, &metal)` (this rebuilds the merged mesh; call it once a frame, and in on_destroy after count = 0). One body: `set_transform`. three.js `new HardMesh(this, geometry, material, capacity)`, `.castShadow/.receiveShadow/.renderOrder/.name`, `mesh.geometry = ..`, `setMatrixAt(i, matrix)`, `setHeatAt(i, h)`, `count`, `visible`, `update()`, `dispose()`.
- Heat: `heat_to_kelvin(heat, cold, hot)` / `heatToKelvin(heat, p)`, `blackbody_color(kelvin)` / `blackbodyColor(kelvin, out)` for spark tints and lights.
- Gears: `GearTrain::new(cap)`, `plant(count, seed)`, `solve(&GearTrainParams { origin, direction, side, time, .. })`, then `teeth_of/pitch_radius_of/tip_radius_of/scale_of(i, gear_pitch_fraction(&shape))/angle_of/rate_of/yaw_of/position_of/contact_of`. Grinding sparks: `GrindContact::new()`, `GrindContact::rim_velocity(..)`, `grind.solve(contact, normal, slide, &grind_params)`, then for each jet `grind.jet(j, &mut emit)` before `fx.emit`.
- A HardSurface body as a Projectile's shape: `hard_surface_shape(label, geometry.mesh(), cast_shadow)`.
- Known gaps: no environment map, so envIntensity does nothing and the metal's sides read darker and warmer than the reference's (which reflects its HDR sky). The default sawblade has 3780 vertices natively against the reference's 3778 (one crease-angle tie). Spell lights that the reference recolours by blackbody (quench) keep their lightColor; the intensity part can ride on `light_shimmer`.
- A HardSurface body as a three.js Projectile's shape (sawline offcuts): `shape: (g) => material.shapeOptions(name, g)` then `material.adopt(projectile.shape!)`; native `hard_surface_shape(..)` and `material.set(fx.shapes.get_mut(p.body()))` each frame. Bodies flown by the spell itself off ShatterField dice (shrapnel): read `records()`, fly them in the spell, draw with HardMesh per variant (`i % variants`, slot `i / variants`); the field itself is never updated, so never drawn.

### LiquidSurface (vfx/liquid_surface.rs, .ts, liquid_surface.wesl) — examples: abilities/blood/crimsontide (WAVE, crust), abilities/tide/tiderush (WAVE + bound Caustics), abilities/tide/undertow (POOL + bound Caustics)
A subdivided sheet of liquid laid over the floor: Gerstner swell (four components A..D), chop/detail noise, eight ripple packets, a WAVE crest (height, back/face decay, curl, ragged lip), a flow field that advects foam and a two-phase crust (lava skin with seams), lit with fresnel, sky reflection (`env_reflect`) and depth tint. The reference reads no scene colour (only depth for the soft contact fade), so there is no Refract here.
- Native: in new(fx) `LiquidSurface::new(fx, LiquidOptions { segments: 96, mode: LiquidMode::Wave | Pool, depth_write, double_side, render_order, name })` (starts hidden). Every frame: `set_placement(anchor, along, up)` (anchor: centre of the sheet, its height is the sheet's height above the floor), `set_visible(fx, b)`, `update(fx, c.age, &LiquidParams { size_x, size_z, fill, wave_front, crest_height, .., ..default() })`. Keep the LiquidParams you gave it: `lip_position(&p, across)` (-1..1 across the crest) and `lip_height(&p)` read the crest from it. Ripples: `ripple(u, v, strength, Some(c.age))` with u, v in -1..1 of the half-extents (u along), or `ripple_at_world(pos, strength, Some(c.age))`; `clear_ripples()` on spawn, `reset(fx)` on destroy (hides it, clears ripples). `uniforms()` is the LiquidU a Caustics net binds. `liquid_params()` / `LiquidParams::default()` = the reference's defaults: fields you don't write keep them, as the reference's module-level params block does.
- three.js: `new LiquidSurface({ segments, mode: LiquidMode.WAVE | POOL, depthWrite, doubleSide, renderOrder, name })`, `this.group.add(surface.object3D)`, then `setPlacement(anchor, direction, up)`, `surface.visible = ..`, `update(this.age, p)` with a module-level `p = liquidParams()`, `lipPosition(p, out, across)`, `lipHeight(p)`, `ripple(u, v, strength, now)`, `rippleAtWorld(pos, strength, now)`, `clearRipples()`, `reset()`, `dispose()`; `uniforms` for Caustics.bindSource.
- Gotcha (the reference's own): `melt_glow` (default 1.2) and `seam_glow` are not gated by `crust`; a water sheet with foam must set both to 0 or it glows `color_hot`. `crust_form` / `crust_break` double as foam's speed gate (tiderush/undertow write foamGateLow/High into them).
- Seen in pictures, both engines against the reference: WAVE with crest curl, ragged lip, swell, chop, ripples and the crust coming in with the break (crimsontide; the crust only at wide-shot scale), WAVE with foam and a travelling window (tiderush), POOL with the vortex flow field and foam (undertow; its ripple_at_world packets run but aren't distinguishable under the foam in the wide pictures). Not exercised by a spell yet: `double_side: false`.
- A depth-writing POOL with crowns laid through clear_ripples() + ripple() each frame (brinelock; the reference writes its uniform array after update, same result): matches the reference.
- A crust-dominated POOL with emissive (magma) seen against the reference in both engines: black plates, glowing seams, ring tears where blobs land, the cool closing to a dark-red slab: matches, no change needed.

### Caustics (vfx/caustics.rs, .ts, caustics.wesl) — examples: abilities/tide/tiderush, abilities/tide/undertow (both WAVE source, DISC shape, bound to a LiquidSurface)
A ground quad that draws the light a refracting surface focuses onto the floor: a height field h(xz) is sampled six times for its Hessian, light lands at `xz - (1 - 1/ior) * depth * grad h` and its brightness is 1/|det J| per colour channel (dispersion), so filaments appear where the map folds; `absorb` darkens it under deep water. Sources: SCROLL (its own drifting cell/ridge noise), WAVE (the LiquidSurface height field: swell, chop, crest, ripples), CUSTOM (your WESL chunk). Envelopes: DISC (radius around `centre`), CONE (a projector at `projector_height` with `cone_angle`, leaning along `light_axis`), LANE (a strip `lane_width` wide from `span_back` behind to `span_front` ahead of `front`, along local +Z). Output is premultiplied: `additive: true` adds light, false lays the net over the floor (oil, ink).
- Native: in new(fx) `Caustics::new(fx, CausticsOptions { source: CausticSource::Wave, shape: CausticShape::Disc, additive: true, depth_test: true, render_order: 7.0, name: Some(..), ..default() })` (CUSTOM: `custom: "<wesl with fn caustic_height(xz: vec2<f32>) -> f32 and fn caustic_ridge(xz: vec2<f32>) -> f32>"` and `uniforms: vec![("name", Ty::F32)]`, read as `u_name()`, set with `set_uniform("name", Vec4)`). On spawn `reset(fx)` (shows it, clears ripples). Every frame: `set_visible(fx, b)` and `update(fx, &CausticsParams { centre: Some(..), yaw, radius, fade, depth, ior, gain, .., ..default() })`. On destroy `clear_ripples()` and `set_visible(fx, false)`.
- Binding to a LiquidSurface: natively `bind_source(surface.uniforms(), None)` COPIES the 25 CAUSTIC_BOUND_KEYS (half, seed, now, swell, chop, crest, ripples, ...) — call it EVERY FRAME, after `surface.update` and before `net.update` (three.js binds the boxes once, in createShaders, as the reference does). While bound, update() leaves those keys alone. The net's frame is the sheet's mirror image across the lane (the reference's handedness note): use `yaw = atan2(-dir.z, dir.x)` so the quad's +X lies along the sheet's axis, centre on the sheet's anchor at y 0, and author the swell in mirror pairs.
- three.js: `new Caustics(this.group, { source, shape, custom, uniforms, additive, depthTest, renderOrder, name })`, `bindSource(surface.uniforms)` once, `reset()`, `setVisible(b)`, `update(p)` with a module-level `p = causticsParams()` (`p.centre = someVector3`), `ripple(u, v, strength, now)`, `clearRipples()`, `setAdditive(b)`, `dispose()`.
- Seen in pictures: WAVE + DISC, additive, depth-tested (tiderush close-ups in both engines: the red/blue fold fringe on the floor just ahead of the crest face, matching between the engines; the reference picture script has no close-up camera, so the reference was compared only at the wide shot, where the net is too faint to judge). Compile-checked and unit-tested only (code generation for every source/shape variant, every uniform read): SCROLL and CUSTOM sources, CONE and LANE envelopes, `light_axis`, `additive: false`, `depth_test: false`, `set_uniform`. Compare with the reference when your spell (geyser, brinelock, godspear, solarlens, magma) uses one.
- SCROLL source + CONE envelope with a tilted light_axis and projector_height = the drop (solarlens): cell wash before ignition, tight cone after, fringes: match.
- SCROLL source + LANE envelope (godspear: light_axis set, front locked to sweep × 0.5, lane twice the cast) seen in close-ups against the reference in both engines: matches, no change needed.

---

## Appendix C: picture scripts

Set `SB` to a work folder that holds `games/` (test games named `sbn<N>` for native and `sbt<N>` for three.js) and `shots/`. `N` picks the test game, so several people or runs can work side by side. All the native test games share one cargo target folder, `$SB/games/sbn1/target`, so they don't each rebuild the engine. If you do this, give each native test game its own package name in `Cargo.toml`, with `[lib] name = "sbn"`. Each picture is 960×540.

Example:

```bash
SB=~/spellwork N=1 RECAST=6 ./shotnx.sh rime 0.4 1 2 4
```

### shotnx.sh (native)

```zsh
#!/bin/zsh
# shotnx.sh <spell> <seconds...>: native pictures from the test game $SB/games/sbn$N, to $SB/shots/.
# It starts again when the game couldn't get its port. RECAST=<s>: lets the first cast play out
# for <s> seconds, casts again and times the pictures from that cast (exact times, and the
# spell's second use). Env: DIST, SEED, FROM=x,y,z AT=x,y,z (camera).
S=${SB:?set SB to a work folder holding games/ and shots/}
cd $S/games/sbn$N || exit 1
spell=$1; shift
log=$S/shots/n$N-$spell.log
for try in 1 2 3 4 5; do
  z3d stop >/dev/null 2>&1
  CARGO_TARGET_DIR=$S/games/sbn1/target SPELL=$spell z3d run --headless > $log 2>&1 &
  ok=0
  for i in {1..900}; do
    grep -q "couldn't listen" $log && break
    grep -q "error\[" $log && { grep -m5 -A6 "error\[" $log; exit 1 }
    grep -q "cast: Travel" $log && { ok=1; break }
    sleep 0.5
  done
  grep -q "couldn't listen" $log && ok=0
  [[ $ok == 1 ]] && break
  z3d stop >/dev/null 2>&1; pkill -f "sbn$N/" 2>/dev/null; sleep $(( 2 + RANDOM % 4 ))
done
[[ $ok == 1 ]] || { echo "the game didn't start"; exit 1 }
z3d pause >/dev/null
if [[ -n "$RECAST" ]]; then
  z3d step --seconds $RECAST >/dev/null
  z3d press jump >/dev/null
  z3d step 1 >/dev/null
fi
last=0
for t in "$@"; do
  z3d step --seconds $(( t - last )) >/dev/null
  last=$t
  if [[ -n "$FROM" ]]; then z3d shot -o $S/shots/n$N-$spell-$t.png --from $FROM --at ${AT:-0,1.35,0} --size 960x540 | grep Measured; else z3d shot -o $S/shots/n$N-$spell-$t.png --size 960x540 | grep Measured; fi
done
grep -iE "error|panic|wgsl|wesl|failed" $log | grep -v "^warning" | cut -c1-300 | head -8
z3d stop >/dev/null 2>&1
```

### shottx.sh (three.js)

```zsh
#!/bin/zsh
# shottx.sh <spell> <seconds...>: three.js pictures from the test game $SB/games/sbt$N, to $SB/shots/.
# RECAST=<s>: lets the first cast play out for <s> seconds, casts again and times the pictures
# from that cast (exact times, and the spell's second use). Env: DIST, SEED, FROM=x,y,z AT=x,y,z (camera).
S=${SB:?set SB to a work folder holding games/ and shots/}
cd $S/games/sbt$N || exit 1
spell=$1; shift
log=$S/shots/t$N-$spell.log
z3d stop >/dev/null 2>&1
pkill -f "games/sbt$N/.z3d/data" 2>/dev/null; sleep 1; rm -f .z3d/data/Singleton*
[[ -n "$DIST" ]] && export VITE_DIST=$DIST
[[ -n "$SEED" ]] && export VITE_SEED=$SEED
VITE_SPELL=$spell z3d run --headless > $log 2>&1 &
for i in {1..90}; do grep -q "is running in\|couldn't start" $log && break; sleep 1; done
for i in {1..40}; do z3d query "Arena" --show Arena.cast --show Arena.error 2>/dev/null | grep -q "travel\|impact\|fade\|couldn" && break; sleep 0.5; done
z3d pause >/dev/null
if [[ -n "$RECAST" ]]; then
  z3d step --seconds $RECAST >/dev/null
  z3d press jump >/dev/null
  z3d step 1 >/dev/null
fi
last=0
for t in "$@"; do
  z3d step --seconds $(( t - last )) >/dev/null
  last=$t
  if [[ -n "$FROM" ]]; then z3d shot -o $S/shots/t$N-$spell-$t.png --from $FROM --at ${AT:-0,1.35,0} --size 960x540 | grep Measured; else z3d shot -o $S/shots/t$N-$spell-$t.png --size 960x540 | grep Measured; fi
done
z3d query "Arena" --show Arena.cast --show Arena.error 2>&1 | head -1
grep -iE "browser (error|warning)" $log | cut -c1-500 | head -6
z3d stop >/dev/null 2>&1
```

### shotr.mjs (the reference, served on port 5198)

It uses the Playwright install that z3d keeps in `~/.z3d/web/`.

```js
// shotr.mjs <spell> <seconds...>: the reference (threejs-vfx on :5198) casting the spell; a picture
// at each time. Pictures: $SB/shots/r-<spell>-<t>.png. Env: DIST, CAM="x,y,z" AT="x,y,z".
import { createRequire } from "node:module";
const require = createRequire(process.env.HOME + "/.z3d/web/");
const { chromium } = require("playwright");
const S = process.env.SB; // work folder; pictures go to $SB/shots/
const [spell, ...times] = process.argv.slice(2);
const browser = await chromium.launch({ channel: "chromium", headless: true, args: ["--ignore-gpu-blocklist", "--use-angle=metal"] });
const page = await browser.newPage({ viewport: { width: 960, height: 540 } });
page.on("pageerror", (e) => console.log("pageerror:", e.message.slice(0, 400)));
await page.goto("http://127.0.0.1:5198/");
await page.waitForFunction(() => window.app?.abilities, null, { timeout: 30000 });
// Hide the reference's panels.
await page.addStyleTag({ content: "body > *:not(canvas) { display: none !important; } canvas { display: block !important; }" });
const ok = await page.evaluate(async ([id, dist, cam, at]) => {
  const app = window.app;
  const { settings } = await import("/src/config/settings.js");
  const ready = await app.abilities.warm(id);
  if (!ready) return "couldn't warm";
  const c = settings[id];
  const d = dist ?? Math.max(c.range * 0.7, c.minRange ?? 0);
  if (cam) {
    const camera = app.camera ?? app.renderer?.camera ?? app.scene?.camera;
    window.__cam = { cam, at };
  }
  app.abilities.clear?.();
  const a = app.abilities.cast({ x: 0, y: 0, z: 0 }, { x: 0, y: 0, z: -1, copy() {}, }, d, id);
  return a ? "cast" : "no cast";
}, [spell, process.env.DIST ? Number(process.env.DIST) : null, process.env.CAM ?? null, process.env.AT ?? null]).catch((e) => "error: " + e.message.slice(0, 300));
console.log(spell, ok);
let last = 0;
for (const t of times) {
  await page.waitForTimeout((Number(t) - last) * 1000);
  last = Number(t);
  await page.screenshot({ path: `${S}/shots/r-${spell}-${t}.png` });
}
await browser.close();
```

A sheet that sets the three rows side by side (reference, native, three.js) at each time makes comparison quick. Any image tool will do.

### Setup gotchas (found 2026-12-09)

- shotnx.sh waits for `cast: Travel`; a spell whose travel is shorter than a frame never logs it
  and the script hangs. Accept Impact too for those.
- Compute the reference's hash-based choices in f64 natively (sealscript, soulchain, grovecall),
  or the picks differ from three.js.

- The working setup lives in `~/spellwork`: `threejs-vfx/` (reference, with the editor stand-in
  `src/ui/NoGui.js`), the three scripts, `sheet.py` (PIL; rows ref/native/three) and test games
  `sbn1..4` / `sbt1..4`.
- three.js test games: with `src/packs/spellbook` a symlink, Vite resolves it to the real path and
  the pack's `../../z3d` import fails. Add `resolve: { preserveSymlinks: true }` to the game's
  `vite.config.ts`.
- Native test games: set `[lib] name = "sbn"` in each `Cargo.toml` and call `sbn::main()` in
  `src/main.rs`, so copies of one game build on the shared target.
- If port 5198 is already taken, Vite moves the reference to the next port. `shotr.mjs` reads
  `REF_PORT` (default 5199 in the working copy).
