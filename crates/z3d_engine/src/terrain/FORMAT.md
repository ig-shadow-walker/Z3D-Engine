# Z3D terrain format, version 2

A terrain is a folder under the game's `assets/`, usually `assets/terrain/<name>/`. It holds
one settings file, `terrain.toml`, and up to four files per region. Z3D's engine
(`crates/z3d_engine/src/terrain`) and the three.js port read the same files. The data model
is Terrain3D's (https://github.com/TokisanGames/Terrain3D, MIT); the files are Z3D's own.

```
assets/terrain/hills/
  terrain.toml
  _00_00.height.r32   _00_00.control.u32   _00_00.color.png   _00_00.instances.bin
  -01_00.height.r32   -01_00.control.u32   -01_00.color.png
```

## World layout

- The world is a grid of up to 32×32 **regions**. Their **locations** run from -16 to 15 on
  each axis, X then Z.
- A region is `region_size` × `region_size` **pixels** (64, 128, 256, 512, 1024 or 2048).
  One pixel is one vertex of the terrain mesh at full detail.
- Vertices are `vertex_spacing` metres apart, so a region covers
  `region_size * vertex_spacing` metres on each side.
- Region (0, 0)'s corner (its pixel 0, 0) is at the world origin. Region (rx, rz) covers world X
  from `rx * region_size * vertex_spacing` to `(rx + 1) * region_size * vertex_spacing`, and
  likewise on Z. +Y is up. The terrain has no transform of its own.
- Pixel (px, pz) of region (rx, rz) is the vertex at world X `(rx * region_size + px) * vertex_spacing`
  and world Z `(rz * region_size + pz) * vertex_spacing`.
- From a world position to a pixel: `vgrid = floor(world.xz / vertex_spacing)`, then
  `location = floor(vgrid / region_size)` and `pixel = vgrid - location * region_size`.
- Between two vertices the height is the bilinear blend of the four around the point.
- Outside regions there's no data. What's drawn there is set by `world_background` (see below).

## Location names

Each region's location is written as two three-character fields, X then Z, as Terrain3D
names its files. A value of 0 or more is `_` then two digits; a negative value is `-` then two
digits of its absolute value.

| location   | name     |
|------------|----------|
| (0, 0)     | `_00_00` |
| (-1, 2)    | `-01_02` |
| (15, -16)  | `_15-16` |

## terrain.toml

TOML. Every key is optional and has the default shown. Readers must reject keys they don't
know, and `version` values above the one they read.

```toml
version = 2             # this format's version
region_size = 256       # 64, 128, 256, 512, 1024 or 2048
vertex_spacing = 1.0    # metres between vertices, more than 0
regions = ["_00_00", "-01_00"]   # the regions that exist, by location name

[files]                 # which regions have each file (see "Which files there are")
height = ["_00_00", "-01_00"]
control = ["_00_00", "-01_00"]
color = ["_00_00"]
instances = []

[mesh]                  # how the mesh is drawn (no effect on the data)
size = 48               # vertices along a clipmap tile, even, 8-256
lods = 7                # rings of detail, 1-10
cull_margin = 0.0       # metres added above and below the height range for culling
cast_shadows = true

[material]              # Terrain3D's material settings
world_background = "flat"   # "none" (no ground outside regions), "flat" or "noise"
texture_filtering = "linear_anisotropic"  # or "linear", "nearest_anisotropic", "nearest"
ground_level = 0.0      # the flat background's height
region_blend = 0.25     # how wide the blend from regions to the background is, 0.001-1
auto_shader = true      # pick textures by slope and height where the control map says auto
auto_slope = 1.0
auto_height_reduction = 0.1
auto_base_texture = 0   # on slopes
auto_overlay_texture = 1    # on flat ground
dual_scaling = false
dual_scale_texture = 0
dual_scale_reduction = 0.3
tri_scale_reduction = 0.3
dual_scale_far = 170.0
dual_scale_near = 100.0
macro_variation = true
macro_variation1 = [0.88, 0.94, 0.85]   # linear RGB tints
macro_variation2 = [0.96, 0.9, 0.84]
macro_variation_slope = 0.333
noise1_scale = 0.04
noise1_angle = 0.0
noise1_offset = [0.5, 0.5]
noise2_scale = 0.076
projection = true       # project textures sideways on slopes steeper than 45°
flat_terrain_normals = false
distant_normal_scale = 2.0
blend_sharpness = 0.5
bias_distance = 512.0
mipmap_bias = 1.0
depth_blur = 0.0
world_noise_max_octaves = 4
world_noise_min_octaves = 2
world_noise_lod_distance = 7500.0
world_noise_scale = 5.0
world_noise_height = 32.0
world_noise_offset = [0.0, 0.0, 0.0]
debug_view = "none"     # see "Debug views"
heightmap_black_height = -100.0
heightmap_white_height = 300.0
show_vertex_grid = false
show_region_grid = false
show_contours = false
contour_interval = 100.0
show_slope = false
slope_angle_low = 15.0
slope_angle_high = 45.0

[collision]             # Terrain3D's collision settings (with a 3D physics engine)
mode = "full"           # "full" (every region), "dynamic" (around the target) or "off"
radius = 64             # dynamic: vertices around the target that collide, 16-256
shape_size = 16         # dynamic: vertices along a piece's side, 8-64, a multiple of 8
member_of = 1           # physics layers the ground is in (bits; Terrain3D's layer)
collides_with = 0xFFFFFFFF  # physics layers it collides with (Terrain3D's mask)
friction = 1.0
restitution = 0.0
rebuild_delay = 0.25    # seconds without changes before collision and navmesh rebuild

[[textures]]            # ground texture 0, then 1, ... (at most 32)
name = "rock"
albedo = "textures/rock_albedo_height.png"   # PNG, path relative to assets/
normal = "textures/rock_normal_rough.png"    # PNG, path relative to assets/
albedo_color = [1.0, 1.0, 1.0, 1.0]          # tint, multiplied onto albedo
normal_depth = 1.0
ao_strength = 0.5       # 0-1
ao_light_affect = 0.0
roughness = 0.0         # added to the texture's roughness, -1 to 1
uv_scale = 0.1          # repeats per metre
detiling_rotation = 0.0
detiling_shift = 0.0
```

A `recipe.toml` beside it is `z3d terrain generate`'s (how to make the land), not part of this
format: readers ignore it.

`regions` lists every region. A region's files that are missing hold its map's default (see
below). A region file whose location isn't listed is ignored.

### Which files there are

`[files]` lists, for each of a region's four files, the regions that have one: `height`
(`.height.r32`), `control` (`.control.u32`), `color` (`.color.png`) and `instances`
(`.instances.bin`), each a list of location names (a missing key is an empty list). Readers
read only the files listed, so a game on the web doesn't ask its server for files that aren't
there; a region not listed for a map holds that map's default, even if a file is there. A
listed file that's missing also holds the default.

Without `[files]` (version 1 files, and files written by hand) readers try every region's four
files and take the missing ones as defaults. Writers write `[files]` with `version = 2`, listing
exactly the files in the folder after they save. z3d's writers leave out a colour map that's all
default and an instances file with no instances.

### Collision

A reader with physics builds static heightfields whose surface is the drawn one: a vertex
for every pixel at the height the mesh draws it (with the flat background's blend at region
edges), each square between four vertices split into two triangles along the diagonal from
pixel (px, pz) to (px + 1, pz + 1), and no triangles touching a hole. `full` makes one per
region, `region_size + 1` vertices a side (the last row and column come from the next region,
or the background outside regions); `dynamic` makes `shape_size` pieces on a grid of
`shape_size` vertices around the target, keeping those whose centre is within `radius`. Where
there's no region there's no collision. The navmesh's ground is the same triangles, leaving
out holes and, once any pixel's navigation bit is set, every triangle without the bit at all
three corners.

### Ground textures

Textures are channel packed as Terrain3D packs them:

- `albedo`: RGB is the colour (sRGB) and A the height (0-1, for height blending).
- `normal`: RGB is the normal map, OpenGL convention (+Y, green up), and A the roughness. AO
  may be baked into the normal's length: `normal * (sqrt(ao) * 0.5 + 0.5)`.

All albedo files must be the same size, and all normal files the same size, square with a
power-of-two side. A texture without an albedo file is white with height 0.5; one without a
normal file is flat with roughness 1. With no `[[textures]]` at all, Z3D draws its own
procedural set: rock (0), grass (1), dirt (2) and snow (3).

### Mesh assets

`[[meshes]]` are the meshes the instancer scatters over the ground (Terrain3D's mesh assets):
grass, rocks, bushes. A mesh's **id** is its place in the list, from 0; the instances files
name meshes by id. At most 256. Every key is optional:

```toml
[[meshes]]              # mesh 0, then 1, ...
name = "grass"
enabled = true          # false: its instances stay in the files but aren't drawn
scene = ""              # a glTF file (.glb/.gltf), path relative to assets/; empty: a card
lods = []               # or one glTF file per LOD, nearest first, instead of scene
generated_faces = 2     # the card: this many quads crossed about the up axis, 1-3
generated_size = [1.0, 1.0]     # the card's width and height, metres
height_offset = 0.0     # metres added along each instance's up axis when it's placed
density = 1.0           # instances per square metre when scattered without a density
cast_shadows = true
last_lod = 9            # the farthest LOD drawn, 0-9
last_shadow_lod = 9     # the farthest LOD that casts shadows, 0-9
lod_ranges = []         # each LOD's far distance from the camera, metres
wind_strength = 0.0     # metres the mesh's top sways in the wind
wind_speed = 1.0
wind_direction = [1.0, 1.0]     # X, Z
[meshes.material]       # optional: replaces the glTF's materials (or the card's)
albedo = ""             # a picture, path relative to assets/
albedo_color = [1.0, 1.0, 1.0, 1.0]     # sRGB, multiplied onto albedo
normal_map = ""         # a normal map (its RGB, OpenGL convention), read linear
roughness_map = ""      # roughness in green, or a channel list: "rock_nrm_rgh.png#roughness=a"
roughness = 0.8         # multiplies roughness_map
metallic = 0.0
alpha_cutoff = 0.0      # pixels with alpha below this are see-through; 0: opaque
double_sided = false
```

- **The mesh.** With `scene`, the glTF's meshes named `*LOD0`, `*LOD1`, ... (any case) are its
  LODs in that order; without such names, its meshes in node order; at most 10. With `lods`,
  each file's first mesh is one LOD. Node transforms in the file are ignored: a mesh is drawn
  as its vertices are, its origin on the instance's position.
- **The card**, when `scene` and `lods` are empty: `generated_faces` vertical quads,
  `generated_size[0]` wide and `generated_size[1]` tall, standing on their bottom edge at the
  origin, turned `i * 180° / generated_faces` about +Y. UV (0, 0) is the picture's top left
  (the quad's top left seen from +Z). Normals point up (+Y). One LOD. Without a material, or
  with one without `albedo`, it shows Z3D's grass picture with an alpha cutoff of 0.5; it's
  drawn from both sides.
- **LOD ranges.** LOD `i` is drawn from `lod_ranges[i - 1]` (0 for LOD0) to `lod_ranges[i]`
  metres, measured from the camera to the nearest point of the instance's cell; past the
  last drawn LOD's range, nothing. A range of 0 has no end. Missing ranges are `(i + 1) * 32`,
  except the last LOD drawn (`min(last_lod, LOD count - 1)`), whose default is at least 128.
- **Wind.** A vertex at height fraction `h` up the mesh (0 at its lowest vertex, 1 at its
  highest) sways up to `wind_strength * h²` metres, mostly along `wind_direction`.

## Region files

All are optional. In the three maps, rows run from the region's -Z edge to +Z (pixel row
pz = 0 first), and each row runs from -X to +X (px = 0 first). A file of the wrong size is an
error.

### `<location>.height.r32`: heights

`region_size²` 32-bit IEEE-754 floats, little-endian, no header: the height in metres of each
vertex. The default is 0.

### `<location>.control.u32`: control

`region_size²` 32-bit unsigned integers, little-endian, no header. Each is Terrain3D's packed
control value. Bit 32 is the highest:

| bits  | field               | range | encode               | decode               |
|-------|---------------------|-------|----------------------|----------------------|
| 32-28 | base texture id     | 0-31  | `(v & 0x1F) << 27`   | `x >> 27 & 0x1F`     |
| 27-23 | overlay texture id  | 0-31  | `(v & 0x1F) << 22`   | `x >> 22 & 0x1F`     |
| 22-15 | blend, base→overlay | 0-255 | `(v & 0xFF) << 14`   | `x >> 14 & 0xFF`     |
| 14-11 | UV angle            | 0-15  | `(v & 0xF) << 10`    | `x >> 10 & 0xF`      |
| 10-8  | UV scale            | 0-7   | `(v & 0x7) << 7`     | `x >> 7 & 0x7`       |
| 7-4   | reserved, write 0   |       |                      |                      |
| 3     | hole                | 0-1   | `(v & 1) << 2`       | `x >> 2 & 1`         |
| 2     | navigation          | 0-1   | `(v & 1) << 1`       | `x >> 1 & 1`         |
| 1     | autoshader          | 0-1   | `v & 1`              | `x & 1`              |

- The blend is `value / 255`: 0 is all base texture, 1 all overlay.
- The UV angle is `value * 22.5` degrees. The shader turns textures by `-value * τ / 16`.
- The UV scale's stored values 0-7 stand for +0%, +20%, +40%, +60%, +80%, -60%, -40% and -20%.
  The shader multiplies UVs by `0.9 - (((value + 3) % 8) + 1) * 0.1`, which is 0.5 for +0%.
- A hole removes the mesh's triangles around that vertex, and its height is undefined.
- Navigation marks the vertex as walkable for navigation meshes.
- Autoshader: the material picks this vertex's textures by slope and height (when
  `auto_shader` is on) instead of using the ids and blend here.

The default is `1` (autoshader on, everything else 0).

### `<location>.color.png`: colour

A PNG of `region_size` × `region_size` pixels, 8 bits per channel. Writers write RGBA.
Readers accept any PNG colour type; a PNG without alpha reads as alpha 128.

- RGB is a colour (sRGB) multiplied onto the ground textures.
- A is a roughness modifier: 128 (0.5) changes nothing; lower is wetter (shinier), higher is
  rougher. The shader works out `wetness = 1 - 2a` and subtracts it from the roughness.

The default is white, alpha 128.

### `<location>.instances.bin`: instances

The region's scattered meshes (Terrain3D's instances), grouped by mesh and **cell**. A cell is
32 × 32 pixels of the region: cell (cx, cz) holds the instances whose pixel position (below)
has `floor(x / 32) == cx` and `floor(z / 32) == cz`, clamped to `0 .. region_size / 32 - 1`.
Engines draw, cull and pick LODs cell by cell.

Binary, little-endian, no padding:

| offset | size | field |
|--------|------|-------|
| 0      | 4    | magic: the bytes `Z3DI` (5A 33 44 49) |
| 4      | 4    | u32 version: 1 |
| 8      | 4    | u32 group count G |
| 12     | …    | G groups, one after another |

Each group is one mesh's instances in one cell:

| size   | field |
|--------|-------|
| 4      | u32 mesh id (its place in `[[meshes]]`) |
| 2      | u16 cell x (cx) |
| 2      | u16 cell z (cz) |
| 4      | u32 instance count N |
| N × 44 | the instances |

Each instance is 44 bytes:

| offset | size | field |
|--------|------|-------|
| 0      | 12   | f32 × 3 position: x, y, z |
| 12     | 16   | f32 × 4 rotation: a unit quaternion x, y, z, w |
| 28     | 12   | f32 × 3 scale: x, y, z |
| 40     | 4    | u8 × 4 tint: r, g, b, a, sRGB, multiplied onto the mesh's colour (255s: none) |

- The position is in the region's space: x and z in **pixels** (vertex grid units, fractions
  allowed) from the region's corner, y in metres. Its world position is
  `((rx * region_size + x) * vertex_spacing, y, (rz * region_size + z) * vertex_spacing)` for
  region (rx, rz), so instances stay on their spot of ground when the spacing changes.
- An instance's world transform is translation · rotation · scale, applied to the mesh's
  vertices: `world = position + rotation * (scale * vertex)`.
- Groups are written sorted by mesh id, then cx, then cz, with no empty groups and no
  repeated (mesh, cx, cz); readers needn't rely on that, nor on the cell numbers (an
  instance's cell is worked out from its position). A region without instances has no file.
- y already includes the mesh's `height_offset`, applied along the instance's up axis
  (`rotation * (0, scale.y, 0) * height_offset`) when it was placed.
- Ids with no `[[meshes]]` entry are kept but not drawn.

## Debug views

`debug_view` replaces the material to show one thing: `checkered`, `grey`, `heightmap`
(black at `heightmap_black_height`, white at `heightmap_white_height`), `jaggedness`,
`autoshader`, `control_texture`, `control_blend`, `control_angle`, `control_scale`,
`colormap`, `roughmap`, `texture_albedo`, `texture_height`, `texture_normal`,
`texture_roughness`, `texture_ao`, and Z3D's `lod` (a colour per clipmap ring).

## Heightmap import and export

These aren't part of the stored format; they're the files the import and export tools read
and write (`z3d_engine::terrain::io`):

- `r16` / `raw`: unsigned 16-bit little-endian, normalised 0-65535 over a height range kept
  separately (as Terrain3D, Unity and Unreal write them).
- `r32`: 32-bit float little-endian, real heights.
- `png`: 16-bit (or 8-bit) greyscale, normalised over a height range.

None of these files hold their size: a square of `sqrt(count)` unless the size is given.

## Versions

| version | change |
|---------|--------|
| 1       | first version |
| 2       | `[files]`: which files each region has. Version 1 files still read (readers try every file). |
