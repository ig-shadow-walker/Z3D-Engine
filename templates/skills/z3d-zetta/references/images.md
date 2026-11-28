# Pictures

`z3d zetta image` draws, edits and combines pictures: concept art to agree on a design,
references to build models from, turnarounds for multi-view models, and backgrounds removed.
Results are saved as files and kept in the person's image library as `image:<id>`, which any
command that takes a picture accepts. Making, editing and combining pictures needs a paid plan
(PLAN_REQUIRED without one); they're far cheaper than models, so iterate on pictures, not models.

## Draw

```bash
z3d zetta image generate -p "a red vintage armchair, studio light, plain background" --for-3d --out art/concepts
```

| Flag | What it does |
| --- | --- |
| `-p`, `--prompt` | What to draw |
| `--for-3d` | A clean, square 1K picture made to be turned into 3D (it picks the size and engine itself, so not with `--engine`) |
| `--subject object\|environment` | With `--for-3d`: an object on a plain background (default), or a whole place |
| `--aspect-ratio 16:9` | `9:16`, `2:3`, `3:4`, `4:5`, `1:1`, `5:4`, `4:3`, `3:2`, `16:9`, `21:9` |
| `--resolution 1K\|2K\|4K` | 4K needs the `pro` engine and a paid plan |
| `--engine flash\|pro` | The image engine (default: the best the plan allows); `z3d zetta catalog engines --images` lists them |
| `--fast` | Prefer the faster engine |
| `--style <file>` (up to 3) | Style reference pictures: pass the project's style references (z3d-concept-style) |
| `--out <folder>` | Where to save |
| `--no-download` | Keep it in the image library only |

## Edit

```bash
z3d zetta image edit art/concepts/chair.png -p "make it dark green velvet" --out art/concepts
z3d zetta image edit image:812 -p "the same chair seen from the back, same lighting" --for-3d
```

Edits keep the design and change what you ask: colourways, damage states, the same character
from the side and back (turnarounds for multi-view 3D).

## Combine 2–14 pictures

```bash
z3d zetta image compose sofa.png lamp.png rug.png -p "a cosy living room with these items" --aspect-ratio 16:9
```

Files, URLs or `image:<id>`, in any mix. Good for mood boards and placing designed pieces
together to check they belong to the same game.

`edit` and `compose` take the same `--aspect-ratio`, `--resolution`, `--engine`, `--for-3d`,
`--subject`, `--fast`, `--out` and `--no-download` flags as `generate`.

## Remove a background

```bash
z3d zetta image remove-bg photo.jpg --out photo-clean.png
```

`z3d zetta generate --remove-bg` does this by itself before building a model.

## The image library

```bash
z3d zetta image list --kind generate --search lamp
z3d zetta image get 812
z3d zetta image download 812 --out art/concepts
z3d zetta image delete 812 --yes
```

## Texture maps from a model's texture

`z3d zetta asset texture-map` draws PBR maps from a model's base-colour texture with AI: normal,
roughness, metalness, emissive and ambient occlusion (paid plans).

```bash
z3d zetta asset texture-map 1234 --map normal --out art/maps
z3d zetta asset texture-map 1234 --map roughness,metalness --apply
z3d zetta asset texture-map ./albedo.png --map normal
```

`--apply` puts the maps on the model and saves it (over the asset's GLB; it can't be undone).
Make roughness and metalness together: they share one packed texture.

## Pictures to models

```bash
z3d zetta image generate -p "a brass desk lamp, plain background" --for-3d --out art/concepts
z3d zetta generate -i image:812 --engine n2.5 --dry-run
```

The JSON from `image generate` has the picture's id (`image:<id>`) and its file path.
