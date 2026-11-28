# Generating models

`z3d zetta generate` makes a 3D model from a text prompt, one picture, or several views. It's
paid: price it with `--dry-run`, then spend with `--max-credits N` (SKILL.md, Money). Each run
makes a new asset in the person's library and prints its id.

## Inputs

Give one of these, never two:

| Input | Flag | Example |
| --- | --- | --- |
| Text (up to 1,024 characters) | `-p`, `--prompt` | `-p "a stylised wooden treasure chest"` |
| One picture | `-i`, `--image` | `-i chest.png`, `-i https://…/chest.jpg`, `-i image:812` |
| Several views | `--view slot=picture`, repeated | `--view front=f.png --view back=b.png` |

- Pictures: a local file (PNG, JPEG or WebP, 128–5000 px per side, at most 8 MB), an `https://`
  URL, or `image:<id>` from the image library. Local files are checked and uploaded for you.
- Views: slots `front`, `back`, `left`, `right`. A `front` and at least one other are required;
  `--draw-missing` draws the missing sides with AI from what you gave.
- Text: no engine builds from words alone. A picture is drawn from the prompt first (after the
  spend is approved), then the model from it. For control, draw the picture yourself first
  (`z3d zetta image generate` with `--for-3d`) and build from it.

## Engines

| `--engine` | Inputs | Quality | Texture | Polygons |
| --- | --- | --- | --- | --- |
| `n2.5` (default) | text, picture, views | `lowpoly`, `high`, `ultra` | standard, detailed | low-poly 1,000–20,000; high up to 1M; ultra up to 2M; quads 500–10,000 on low-poly, up to 150,000 otherwise; `--parts` |
| `np1` | text, picture, views | — | standard, detailed, extreme | 48–20,000 triangles |
| `np1.5` | text, picture, views | — | standard, detailed, extreme | 48–50,000 triangles, or 48–25,000 quads |

`z3d zetta catalog engines` has the exact live limits; `z3d zetta catalog entitlements` what the
plan allows.

## Options

| Flag | What it does |
| --- | --- |
| `--quality lowpoly\|high\|ultra` | n2.5 only: low-poly, high-res (default) or ultra detail (a paid extra) |
| `--no-texture` | Geometry only (cheaper) |
| `--pbr` / `--no-pbr` | PBR materials; on by default for textured models |
| `--texture-quality standard\|detailed\|extreme` | Texture detail; `extreme` (8K) on np1 and np1.5 only |
| `--faces N` | Polygon budget, within the engine's range; another count than the default is a paid extra |
| `--quads` | Quad topology (n2.5 and np1.5) |
| `--parts` | Split into separate editable parts (n2.5, geometry only, not low-poly) |
| `--texture-alignment image\|geometry` | Fit the texture to the picture or to the mesh (default) |
| `--auto-size` | Scale the model to real-world size |
| `--delight` | Remove baked-in lighting from the picture before texturing |
| `--autofix` | Clean up the picture before building (slower) |
| `--compress` | Smaller files with geometry compression (local exports can't read these) |
| `--no-uv` | Skip UV unwrapping |
| `--fast-texture` | Faster standard-quality texturing |
| `--seed N`, `--texture-seed N` | Reproducible results |
| `--remove-bg` | Remove the picture's background first (photos) |
| `--draw-missing` | With `--view`: draw the missing sides |
| `--title`, `--tag` (repeat), `--visibility public\|private` | Library details (private needs a paid plan) |

Options that don't work together are refused before anything is uploaded or spent (exit code 2),
with a message saying what to change. Options the plan doesn't allow: exit code 4.

## Budgets for games

Pick by how close the camera gets and how many there are, not by how good the preview looks:

| Asset | Settings |
| --- | --- |
| Small props, pickups, set dressing (many on screen) | `--engine n2.5 --quality lowpoly --faces 1500` to `5000` |
| Hero props, weapons, vehicles | `--quality lowpoly --faces 8000` to `20000`, or `--engine np1.5` |
| Characters (to rig) | generate at `--quality high`, then `refine retopo --faces 8000 --quads` |
| Buildings, large pieces | `--quality lowpoly --faces 10000` to `20000`; split with `refine segment` if parts move |
| Phones and the web | stay at the low end; check the game's budgets (z3d-render) |
| Stylised, toon or pixel looks | `--quality lowpoly`, simple shapes in the concept; `--texture-quality standard` |

## Waiting and downloading

| Flag | Behaviour |
| --- | --- |
| *(none, for agents)* | Returns at once with the id; then `z3d zetta asset wait <id> --timeout 90s` |
| `--wait` | Waits for the job to finish |
| `--timeout 90s` | Stops waiting after this long; exit code 10, the job keeps running |
| `--out <folder>` | Waits, then downloads the result files there |
| `--format glb` | When downloading: only these formats |
| `--no-wait` | Returns at once, without downloading |

To put a model in the game, use `z3d zetta import <id>` rather than `--out`: it also sizes and
grounds it and records how it was made.

## Examples

```bash
# Text to a low-poly prop
z3d zetta generate -p "a low-poly fox, stylised" --quality lowpoly --faces 3000 --dry-run

# A photo of an object, cleaned up first
z3d zetta generate -i shoe.jpg --remove-bg --engine n2.5 --max-credits 120

# Four views, with the missing back drawn by AI
z3d zetta generate --view front=f.png --view left=l.png --view right=r.png --draw-missing --max-credits 150

# Quads at a fixed budget for a game
z3d zetta generate -i robot.png --engine n2.5 --quality lowpoly --quads --faces 8000 --max-credits 100

# The finest texture detail
z3d zetta generate -i vase.jpg --engine np1.5 --texture-quality extreme --max-credits 200
```
