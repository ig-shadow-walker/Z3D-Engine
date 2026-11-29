# Where the terrain pack's assets come from

- `textures/ground037_*`, `textures/rock023_*`: ambientCG (https://ambientcg.com), CC0 1.0
  Universal (https://docs.ambientcg.com/license/): Ground037 (grass) and Rock023 (cliff), packed
  as Terrain3D packs them (albedo + height, normal + roughness).
- `models/RockA.glb`, `RockB.glb`, `RockC.glb`, `Tunnel.glb` and `brushes/*.png`: from Terrain3D's
  demo and editor (https://github.com/TokisanGames/Terrain3D), MIT, see LICENSE-Terrain3D.txt.
- The brushes were converted from Terrain3D's EXR files to 16-bit greyscale PNG (their red
  channel, 0-1 as 0-65535), as z3d's engine reads PNG; the brush is how strongly an edit applies.
- `demo/` (the demo landscape: terrain.toml, recipe.toml and its regions), `demo.bsn` and
  `prefabs/*.bsn` (Z3D), and `threejs/src/index.ts` (the three.js demo): made for this pack,
  z3d's take on Terrain3D's demo scene (the tunnel and rocks placed in the cave's mouths as its
  demo places them). Remade with `z3d terrain generate --terrain packs/terrain/demo` in a Z3D game
  (the scatter rules run in the engine), then copied into both parts.
