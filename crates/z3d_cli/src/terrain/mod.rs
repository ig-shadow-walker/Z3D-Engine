//! `z3d terrain`'s commands that work on a terrain's files, with no game running: making one
//! (`new`), generating it from its recipe (`generate`), importing and exporting heightmaps,
//! describing it (`info`) and drawing pictures of it from above (`map`). The live commands
//! (sculpting and painting in the running game) are in `crate::agent::terrain`.
//!
//! Terrains are folders in the game's `assets/`, usually `assets/terrain/<name>/` (see the
//! engine's `terrain/FORMAT.md`). The CLI reads and writes them itself ([`files`]), so these
//! commands are quick and need no build. Three.js games read the same files from `public/`:
//! these commands work there too, except that a recipe's scatter rules need Z3D's engine.

pub mod files;
pub mod map;
pub mod noise;
pub mod pack_texture;
pub mod recipe;

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::engine::{Project, Result};
use crate::run::emit;
use files::{Grid, Location, RECIPE_FILE, SETTINGS_FILE, TerrainFolder, in_grid, location_name};
pub use map::MapKind;

/// Which map `z3d terrain export` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ExportMap {
    Height,
    Control,
    Color,
}

/// The game in or above the current folder.
pub fn project() -> Result<Project> {
    let cwd = std::env::current_dir().map_err(|e| format!("Couldn't read the current folder: {e}"))?;
    Project::find(&cwd)
}

/// Where a game's files are: `assets` in a Z3D game, `public` in a three.js game.
pub fn root(project: &Project) -> &'static str {
    if crate::threejs::is_game(&project.dir) { "public" } else { "assets" }
}

/// A terrain's folder by name: `hills` is `assets/terrain/hills` (`public/` in a three.js game),
/// a name with a slash is a path in `assets/`. With no name, the game's only terrain.
pub fn find(project: &Project, name: Option<&str>) -> Result<(String, PathBuf)> {
    let assets = project.dir.join(root(project));
    if let Some(name) = name {
        let source = if name.contains('/') { name.trim_end_matches('/').trim_end_matches("/terrain.toml").to_string() } else { format!("terrain/{name}") };
        return Ok((source.clone(), assets.join(source)));
    }
    let mut found: Vec<String> = std::fs::read_dir(assets.join("terrain"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(SETTINGS_FILE).is_file() || e.path().join(RECIPE_FILE).is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    found.sort();
    match found.len() {
        0 => Err(format!("The game has no terrain in {}/terrain/: `z3d terrain new <name>` makes one.", root(project))),
        1 => {
            let source = format!("terrain/{}", found[0]);
            Ok((source.clone(), assets.join(source)))
        }
        _ => Err(format!("The game has several terrains ({}): say which with --terrain <name>.", found.join(", "))),
    }
}

/// The regions that cover `size` metres centred on `center`.
fn covering(center: [f32; 2], size: (f32, f32), region_metres: f32) -> Result<(Location, Location)> {
    let lo = (((center[0] - size.0 * 0.5) / region_metres).floor() as i32, ((center[1] - size.1 * 0.5) / region_metres).floor() as i32);
    let hi = ((((center[0] + size.0 * 0.5) / region_metres).ceil() as i32 - 1).max(lo.0), (((center[1] + size.1 * 0.5) / region_metres).ceil() as i32 - 1).max(lo.1));
    if !in_grid(lo) || !in_grid(hi) {
        return Err(format!(
            "{} × {} m around ({}, {}) doesn't fit in the 32 × 32 regions of {region_metres} m: make it smaller, or use bigger regions (--region-size).",
            size.0, size.1, center[0], center[1]
        ));
    }
    Ok((lo, hi))
}

/// `z3d terrain new`.
pub fn new(project: &Project, name: &str, size: f32, region_size: u32, spacing: f32, json: bool) -> Result<u8> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("`{name}` isn't a good terrain name: use letters, digits, - and _."));
    }
    let (source, dir) = find(project, Some(name))?;
    let root = root(project);
    if dir.join(SETTINGS_FILE).exists() {
        return Err(format!("{root}/{source}/{SETTINGS_FILE} is there already."));
    }
    let mut folder = TerrainFolder::create(&dir, region_size, spacing)?;
    let rm = folder.region_metres();
    let (lo, hi) = covering([0.0, 0.0], (size, size), rm)?;
    for z in lo.1..=hi.1 {
        for x in lo.0..=hi.0 {
            folder.region_mut((x, z));
        }
    }
    folder.save()?;
    let across = (hi.0 - lo.0 + 1) as f32 * rm;
    let recipe = dir.join(RECIPE_FILE);
    if !recipe.exists() {
        std::fs::write(&recipe, recipe::starter(across)).map_err(|e| format!("Couldn't write {}: {e}", recipe.display()))?;
    }
    // A three.js game imports the terrain's runtime where it loads one; z3d.toml has nothing
    // for it. A Z3D game builds the terrain in with z3d.toml's [terrain].
    let threejs = crate::threejs::is_game(&project.dir);
    let added_table = if threejs { false } else { add_terrain_table(project)? };
    let line = if threejs { format!("const terrain = await Terrain.load(game, \"{source}\");") } else { format!("Terrain {{ source: \"{source}\" }}") };
    if json {
        let mut event = json!({ "event": "terrain_new", "folder": format!("{root}/{source}"), "regions": folder.regions.len(), "metres": across, "added_terrain_table": added_table });
        event[if threejs { "typescript" } else { "bsn" }] = json!(line);
        emit(event);
    } else if threejs {
        println!(
            "Made {root}/{source}/: {} region{} of {rm} m ({across} m across, flat), and a starter {RECIPE_FILE}.",
            folder.regions.len(),
            if folder.regions.len() == 1 { "" } else { "s" }
        );
        println!("Load it in the game (import {{ Terrain }} from \"../z3d/terrain\"):\n  {line}");
        println!("Next: `z3d terrain generate {name}` makes land from the recipe; `z3d terrain map height` shows it.");
    } else {
        println!(
            "Made {root}/{source}/: {} region{} of {rm} m ({across} m across, flat), and a starter {RECIPE_FILE}.",
            folder.regions.len(),
            if folder.regions.len() == 1 { "" } else { "s" }
        );
        if added_table {
            println!("Added a [terrain] table to z3d.toml (the game builds the terrain in).");
        }
        println!("Put it in a scene:\n  {line}");
        println!("Next: `z3d terrain generate {name}` makes land from the recipe; `z3d terrain map height` shows it.");
    }
    Ok(0)
}

/// Adds `[terrain]` to z3d.toml if it isn't there; whether it did.
fn add_terrain_table(project: &Project) -> Result<bool> {
    let path = project.dir.join("z3d.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Couldn't read z3d.toml: {e}"))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| format!("z3d.toml: {}", e.message()))?;
    if table.contains_key("terrain") {
        return Ok(false);
    }
    let mut text = text;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\n# Terrain: landscapes from heightmap regions (`Terrain { source: \"terrain/<name>\" }` in a\n# scene). `z3d terrain` makes, generates and edits them.\n[terrain]\n");
    std::fs::write(&path, text).map_err(|e| format!("Couldn't write z3d.toml: {e}"))?;
    Ok(true)
}

/// A world X and Z given as "x,z".
pub fn parse_xz(text: &str) -> Result<[f32; 2]> {
    let v: Vec<f32> = text.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    if v.len() != 2 || text.split(',').count() != 2 {
        return Err(format!("`{text}` isn't a place: give x,z in metres (like 10,-20)."));
    }
    Ok([v[0], v[1]])
}

/// `z3d terrain import`.
#[allow(clippy::too_many_arguments)]
pub fn import(project: &Project, terrain: Option<&str>, file: &Path, scale: f32, offset: f32, at: Option<&str>, raw_size: Option<&str>, json: bool) -> Result<u8> {
    let (source, dir) = find(project, terrain)?;
    let root = root(project);
    if !dir.join(SETTINGS_FILE).is_file() {
        return Err(format!("There's no terrain at {root}/{source}: `z3d terrain new <name>` makes one first."));
    }
    let mut folder = TerrainFolder::load(&dir)?;
    let bytes = std::fs::read(file).map_err(|e| format!("Couldn't read {}: {e}", file.display()))?;
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let size = match raw_size {
        Some(s) => {
            let (w, h) = s.split_once(['x', 'X']).ok_or("--raw-size is WxH, like 1024x512")?;
            Some((w.trim().parse().map_err(|_| "--raw-size is WxH")?, h.trim().parse().map_err(|_| "--raw-size is WxH")?))
        }
        None => None,
    };
    let (w, h, values) = files::read_heightmap(&bytes, ext, size)?;
    let spacing = folder.spacing;
    // The image's top left corner (default: centred on the origin).
    let corner = match at {
        Some(text) => parse_xz(text)?,
        None => [-(w as f32) * spacing * 0.5, -(h as f32) * spacing * 0.5],
    };
    let start = ((corner[0] / spacing).floor() as i32, (corner[1] / spacing).floor() as i32);
    let s = folder.region_size as i32;
    let end = (start.0 + w as i32 - 1, start.1 + h as i32 - 1);
    let (lo, hi) = ((start.0.div_euclid(s), start.1.div_euclid(s)), (end.0.div_euclid(s), end.1.div_euclid(s)));
    if !in_grid(lo) || !in_grid(hi) {
        return Err(format!("A {w}×{h} heightmap doesn't fit in 32 × 32 regions of {s} pixels there: use bigger regions, or place it nearer the origin with --at."));
    }
    let mut grid = Grid::new(start, (w as usize, h as usize), spacing);
    // Pixels outside the image keep what they have: fill the grid from the terrain first.
    for z in 0..h as usize {
        for x in 0..w as usize {
            let (vx, vz) = (start.0 + x as i32, start.1 + z as i32);
            let l = (vx.div_euclid(s), vz.div_euclid(s));
            let i = grid.index(x, z);
            if let Some(region) = folder.regions.get(&l) {
                let p = (vz.rem_euclid(s) * s + vx.rem_euclid(s)) as usize;
                grid.control[i] = region.control[p];
                grid.color[i] = region.color[p];
            }
            let v = values[z * w as usize + x];
            grid.height[i] = if v.is_finite() { v * scale + offset } else { offset };
        }
    }
    folder.write_grid(&grid, true);
    folder.save()?;
    let (low, high) = folder.height_range();
    if json {
        emit(json!({ "event": "terrain_import", "folder": format!("{root}/{source}"), "size": [w, h], "corner": corner, "regions": folder.regions.len(), "height_range": [low, high] }));
    } else {
        println!("Imported {} ({w}×{h}) into {root}/{source} with its top left corner at ({}, {}): {} regions, heights {low:.2} to {high:.2} m.", file.display(), corner[0], corner[1], folder.regions.len());
        if high - low < 2.0 {
            println!("Heights span less than 2 m: a normalised (0-1) heightmap needs --scale (300-500 is typical).");
        }
    }
    Ok(0)
}

/// `z3d terrain export`.
pub fn export(project: &Project, terrain: Option<&str>, file: &Path, map: ExportMap, json: bool) -> Result<u8> {
    let (source, dir) = find(project, terrain)?;
    let folder = TerrainFolder::load(&dir)?;
    let grid = folder.to_grid().ok_or("The terrain has no regions.")?;
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let (bytes, range) = match map {
        ExportMap::Height => {
            let range = folder.height_range();
            (files::write_heightmap(grid.width as u32, grid.depth as u32, &grid.height, ext, range)?, Some(range))
        }
        ExportMap::Control => (grid.control.iter().flat_map(|c| c.to_le_bytes()).collect(), None),
        ExportMap::Color => {
            if !ext.eq_ignore_ascii_case("png") {
                return Err("The colour map is written as a PNG: give a .png file.".into());
            }
            (files::png_rgba(grid.width as u32, grid.depth as u32, grid.color.iter().flatten().copied().collect())?, None)
        }
    };
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
    }
    std::fs::write(file, bytes).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    let corner = grid.world(0, 0);
    if json {
        emit(json!({ "event": "terrain_export", "file": file, "size": [grid.width, grid.depth], "corner": [corner.0, corner.1], "height_range": range.map(|r| [r.0, r.1]) }));
    } else {
        print!("Wrote {} ({}×{}, top left corner at ({}, {}))", file.display(), grid.width, grid.depth, corner.0, corner.1);
        match range {
            Some((lo, hi)) if !ext.eq_ignore_ascii_case("r32") => println!(": heights {lo:.3} to {hi:.3} m spread over 0-65535 (import with --scale {:.3} --offset {lo:.3}).", hi - lo),
            _ => println!("."),
        }
        let _ = source;
    }
    Ok(0)
}

/// `z3d terrain info`.
pub fn info(project: &Project, terrain: Option<&str>, json: bool) -> Result<u8> {
    let (source, dir) = find(project, terrain)?;
    let root = root(project);
    let folder = TerrainFolder::load(&dir)?;
    let (low, high) = folder.height_range();
    let names = folder.texture_names();
    let bounds = folder.bounds().map(|(start, size)| {
        let s = folder.spacing;
        ([start.0 as f32 * s, start.1 as f32 * s], [(start.0 + size.0 as i32) as f32 * s, (start.1 + size.1 as i32) as f32 * s])
    });
    let (mut holes, mut nav, mut auto, mut pixels) = (0usize, 0usize, 0usize, 0usize);
    for c in folder.regions.values().flat_map(|r| &r.control) {
        let (_, _, _, h, n, a) = files::control_fields(*c);
        holes += h as usize;
        nav += n as usize;
        auto += a as usize;
        pixels += 1;
    }
    let instances = folder.regions.keys().filter(|l| folder.has_instances(**l)).count();
    let has_recipe = dir.join(RECIPE_FILE).is_file();
    if json {
        emit(json!({
            "event": "terrain_info",
            "folder": format!("{root}/{source}"),
            "region_size": folder.region_size,
            "vertex_spacing": folder.spacing,
            "regions": folder.regions.keys().map(|l| location_name(*l)).collect::<Vec<_>>(),
            "bounds": bounds.map(|(a, b)| json!({ "min": a, "max": b })),
            "height_range": [low, high],
            "textures": names,
            "built_in_textures": !folder.has_textures(),
            "pixels": pixels, "holes": holes, "navigation": nav, "autoshader": auto,
            "regions_with_instances": instances,
            "recipe": has_recipe,
        }));
        return Ok(0);
    }
    println!("{root}/{source}: {} region{} of {} pixels, {} m apart ({} m a region)", folder.regions.len(), if folder.regions.len() == 1 { "" } else { "s" }, folder.region_size, folder.spacing, folder.region_metres());
    if let Some((a, b)) = bounds {
        println!("  covers x {} to {}, z {} to {} ({} × {} m)", a[0], b[0], a[1], b[1], b[0] - a[0], b[1] - a[1]);
    }
    println!("  heights {low:.2} to {high:.2} m");
    println!("  textures: {}{}", names.iter().enumerate().map(|(i, n)| format!("{i} {n}")).collect::<Vec<_>>().join(", "), if folder.has_textures() { "" } else { " (z3d's built-in ones)" });
    if pixels > 0 {
        println!("  autoshader on {:.0}% of it, {holes} hole pixels, {nav} navigation pixels", auto as f64 * 100.0 / pixels as f64);
    }
    if instances > 0 {
        println!("  instances in {instances} region{}", if instances == 1 { "" } else { "s" });
    }
    println!("  regions: {}", folder.regions.keys().map(|l| location_name(*l)).collect::<Vec<_>>().join(" "));
    if has_recipe {
        println!("  {RECIPE_FILE}: `z3d terrain generate` remakes it from the recipe");
    }
    Ok(0)
}

/// `z3d terrain map`.
pub fn picture(project: &Project, terrain: Option<&str>, kind: MapKind, out: Option<&Path>, size: u32, json: bool) -> Result<u8> {
    let (source, dir) = find(project, terrain)?;
    let folder = TerrainFolder::load(&dir)?;
    let grid = folder.to_grid().ok_or("The terrain has no regions.")?;
    let (w, h, pixels) = map::draw(&grid, kind, folder.auto_shader(), !folder.has_textures(), folder.region_size, size);
    let name = source.rsplit('/').next().unwrap_or("terrain");
    let path = match out {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(p) => std::env::current_dir().map_err(|e| e.to_string())?.join(p),
        None => project.dir.join(".z3d").join("shots").join(format!("terrain-{name}-{}.png", kind.name())),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
    }
    let buffer = image::RgbImage::from_raw(w, h, pixels).ok_or("the picture's size doesn't match its pixels")?;
    buffer.save_with_format(&path, image::ImageFormat::Png).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    let (x0, z0) = grid.world(0, 0);
    let (x1, z1) = ((grid.start.0 + grid.width as i32) as f32 * grid.spacing, (grid.start.1 + grid.depth as i32) as f32 * grid.spacing);
    let metres_per_pixel = (x1 - x0) / w as f32;
    let names = folder.texture_names();
    let legend: Vec<Value> = names.iter().enumerate().map(|(i, n)| json!({ "texture": i, "name": n, "color": map::texture_color(i as u32, !folder.has_textures()) })).collect();
    let (low, high) = folder.height_range();
    if json {
        emit(json!({ "event": "terrain_map", "path": path, "kind": kind.name(), "size": [w, h], "min": [x0, z0], "max": [x1, z1], "metres_per_pixel": metres_per_pixel, "height_range": [low, high], "textures": legend }));
        return Ok(0);
    }
    println!("{}", path.display());
    println!("  {w}×{h} pixels, {metres_per_pixel} m each: the top left is ({x0}, {z0}), the bottom right ({x1}, {z1}); -Z is up, +X right.");
    println!("  Region edges are dark lines; the origin is a pink cross.");
    match kind {
        MapKind::Height => println!("  Heights {low:.1} to {high:.1} m: blue below 0, sand, green, dark green, brown, white at the top; shaded from the north-west."),
        MapKind::Slope => println!("  Green is flat, yellow 30°, red 45° and steeper."),
        MapKind::Control | MapKind::Texture => {
            let colours: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{i} {n} {}", colour_word(map::texture_color(i as u32, !folder.has_textures())))).collect();
            println!("  Textures: {}.", colours.join(", "));
            if kind == MapKind::Control {
                println!("  Pale: the autoshader picks the texture there. Blue tint: navigation. Black: holes.");
            } else {
                println!("  As the material shows them (the autoshader worked out). Black: holes.");
            }
        }
    }
    Ok(0)
}

/// A rough name for a colour, for the legend.
fn colour_word(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// `z3d terrain generate`.
pub fn generate(project: &Project, name: Option<&str>, seed: Option<u64>, scatter: bool, json: bool) -> Result<u8> {
    let started = Instant::now();
    let (source, dir) = find(project, name)?;
    let root = root(project);
    let recipe_path = dir.join(RECIPE_FILE);
    let text = std::fs::read_to_string(&recipe_path).map_err(|_| format!("There's no {root}/{source}/{RECIPE_FILE}: write one (`z3d terrain new <name>` writes a starter; the z3d-terrain skill lists every layer)."))?;
    let mut recipe = recipe::parse(&text).map_err(|e| format!("{root}/{source}/{RECIPE_FILE}: {e}"))?;
    if let Some(seed) = seed {
        recipe.seed = seed;
    }
    let mut folder = if dir.join(SETTINGS_FILE).is_file() { TerrainFolder::load(&dir)? } else { TerrainFolder::create(&dir, 256, 1.0)? };
    let rm = folder.region_metres();
    let (lo, hi) = match recipe.size {
        Some(size) => {
            let size = match size {
                recipe::Size::Square(s) => (s, s),
                recipe::Size::Rect([w, d]) => (w, d),
            };
            covering(recipe.center, size, rm)?
        }
        None => match folder.bounds() {
            Some((start, size)) => {
                let s = folder.region_size as i32;
                ((start.0 / s, start.1 / s), ((start.0 + size.0 as i32) / s - 1, (start.1 + size.1 as i32) / s - 1))
            }
            None => covering(recipe.center, (512.0, 512.0), rm)?,
        },
    };
    let s = folder.region_size as i32;
    let start = (lo.0 * s, lo.1 * s);
    let size = (((hi.0 - lo.0 + 1) * s) as usize, ((hi.1 - lo.1 + 1) * s) as usize);
    let mut grid = Grid::new(start, size, folder.spacing);
    let made = recipe::build(&recipe, &mut grid)?;
    let keep: Vec<Location> = (lo.1..=hi.1).flat_map(|z| (lo.0..=hi.0).map(move |x| (x, z))).collect();
    let gone: Vec<Location> = folder.regions.keys().filter(|l| !keep.contains(l)).copied().collect();
    for l in &gone {
        folder.remove(*l);
    }
    folder.write_grid(&grid, true);
    folder.save()?;
    let (low, high) = folder.height_range();
    let names = folder.texture_names();
    let pixels = (grid.width * grid.depth).max(1);
    let coverage: Vec<Value> = made.coverage.iter().map(|(t, n)| json!({ "texture": t, "name": names.get(*t as usize), "share": (*n as f64 / pixels as f64 * 1000.0).round() / 1000.0 })).collect();

    // Instances: scattered by the engine's instancer in the game, which reads the new files.
    // A three.js game has no Z3D engine to run it: its instances files stay as they were.
    let has_instances = folder.regions.keys().any(|l| folder.has_instances(*l));
    let threejs = crate::threejs::is_game(&project.dir);
    let scatter_result = if threejs && scatter && !recipe.scatter.is_empty() {
        Some(Err(format!(
            "the recipe's [[scatter]] rules need Z3D's engine (its instancer places them), and this is a three.js game{}. Generate the terrain in a Z3D game and copy its folder here to scatter.",
            if has_instances { "; the regions' .instances.bin are as they were and may not sit on the new ground" } else { "" }
        )))
    } else if !threejs && scatter && (!recipe.scatter.is_empty() || has_instances) {
        Some(apply_scatter(&source, &recipe.scatter, recipe.seed))
    } else {
        None
    };
    let seconds = started.elapsed().as_secs_f32();
    if json {
        let mut event = json!({
            "event": "terrain_generate",
            "folder": format!("{root}/{source}"),
            "seed": recipe.seed,
            "regions": folder.regions.len(),
            "removed": gone.iter().map(|l| location_name(*l)).collect::<Vec<_>>(),
            "size": [size.0 as f32 * folder.spacing, size.1 as f32 * folder.spacing],
            "height_range": [low, high],
            "textures": coverage,
            "autoshader_share": (made.auto_pixels as f64 / pixels as f64 * 1000.0).round() / 1000.0,
            "seconds": seconds,
        });
        match scatter_result {
            Some(Ok(v)) => event["scatter"] = v,
            Some(Err(e)) => event["scatter_problem"] = json!(e),
            None => {}
        }
        emit(event);
        return Ok(0);
    }
    println!(
        "Generated {root}/{source} (seed {}): {} regions, {} × {} m, heights {low:.1} to {high:.1} m, in {seconds:.1} s.",
        recipe.seed,
        folder.regions.len(),
        size.0 as f32 * folder.spacing,
        size.1 as f32 * folder.spacing
    );
    if !gone.is_empty() {
        println!("  Removed regions outside the recipe's size: {}.", gone.iter().map(|l| location_name(*l)).collect::<Vec<_>>().join(" "));
    }
    let painted: Vec<String> = made.coverage.iter().map(|(t, n)| format!("{} {:.0}%", names.get(*t as usize).cloned().unwrap_or_else(|| format!("texture {t}")), *n as f64 * 100.0 / pixels as f64)).collect();
    println!("  Painted: {}{}autoshader {:.0}%.", painted.join(", "), if painted.is_empty() { "" } else { ", " }, made.auto_pixels as f64 * 100.0 / pixels as f64);
    match scatter_result {
        Some(Ok(v)) => {
            let placed: Vec<String> = v["meshes"].as_array().into_iter().flatten().map(|m| format!("{} {}", m["placed"], m["mesh"].as_str().unwrap_or("?"))).collect();
            if !placed.is_empty() {
                println!("  Scattered (in the game, saved): {}.", placed.join(", "));
            }
        }
        Some(Err(e)) => println!("  Instances weren't scattered: {e}"),
        None => {}
    }
    if threejs {
        println!("  The game shows it when its page loads again; `z3d terrain map height` draws it from above.");
    } else {
        println!("  A running game shows it as it reloads; `z3d terrain map height` draws it from above.");
    }
    Ok(0)
}

/// Scatters the recipe's instances in the game (started in the background if it isn't
/// running), from the terrain's files as just written, and saves them.
fn apply_scatter(source: &str, rules: &[toml::Table], seed: u64) -> std::result::Result<Value, String> {
    let rules: Vec<Value> = rules
        .iter()
        .map(|t| {
            let mut v = serde_json::to_value(t).unwrap_or(Value::Null);
            // The recipe's seed moves the scatter too, as it moves the land.
            let own = v["seed"].as_u64().unwrap_or(0);
            v["seed"] = json!(own.wrapping_add(seed));
            v
        })
        .collect();
    let (_, session) = crate::agent::running_game()?;
    let params = json!({ "source": source, "scatter": { "rules": rules, "reload": true } });
    // A game that just started may still be loading the terrain.
    let started = Instant::now();
    loop {
        match session.call("z3d.terrain_set", Some(params.clone())) {
            Err(e) if (e.contains("still loading") || e.contains("started loading")) && started.elapsed().as_secs() < 60 => std::thread::sleep(std::time::Duration::from_millis(300)),
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covering_regions_centre_on_the_middle() {
        assert_eq!(covering([0.0, 0.0], (512.0, 512.0), 256.0).unwrap(), ((-1, -1), (0, 0)));
        assert_eq!(covering([0.0, 0.0], (100.0, 100.0), 256.0).unwrap(), ((-1, -1), (0, 0)));
        assert_eq!(covering([128.0, 128.0], (256.0, 256.0), 256.0).unwrap(), ((0, 0), (0, 0)));
        assert!(covering([0.0, 0.0], (20000.0, 100.0), 256.0).is_err());
        assert_eq!(parse_xz("10,-20").unwrap(), [10.0, -20.0]);
        assert!(parse_xz("10").is_err());
    }

    fn game(name: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("z3d-terrain-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("z3d.toml"), "start_scene = \"scenes/main.bsn\"\n").unwrap();
        Project { dir, name: name.into() }
    }

    fn heights(project: &Project) -> Vec<f32> {
        let folder = TerrainFolder::load(&project.dir.join("assets/terrain/hills")).unwrap();
        folder.to_grid().unwrap().height
    }

    /// The commands on files: new, generate (the same seed, the same land), info, map, export and
    /// import back.
    #[test]
    fn offline_commands() {
        let project = game("offline");
        new(&project, "hills", 200.0, 64, 1.0, false).unwrap();
        let dir = project.dir.join("assets/terrain/hills");
        assert!(dir.join(SETTINGS_FILE).is_file() && dir.join(RECIPE_FILE).is_file());
        let settings = std::fs::read_to_string(project.dir.join("z3d.toml")).unwrap();
        assert!(settings.contains("[terrain]"));
        assert!(new(&project, "hills", 200.0, 64, 1.0, false).unwrap_err().contains("already"));
        new(&project, "other", 64.0, 64, 1.0, false).unwrap();
        assert_eq!(std::fs::read_to_string(project.dir.join("z3d.toml")).unwrap().matches("[terrain]").count(), 1, "added once");
        assert!(find(&project, None).unwrap_err().contains("several"));
        std::fs::remove_dir_all(project.dir.join("assets/terrain/other")).unwrap();
        assert_eq!(find(&project, None).unwrap().0, "terrain/hills");

        // 200 m of 64 m regions: 4 × 4 regions, flat.
        let folder = TerrainFolder::load(&dir).unwrap();
        assert_eq!(folder.regions.len(), 16);
        assert!(heights(&project).iter().all(|h| *h == 0.0));

        generate(&project, None, None, false, false).unwrap();
        let first = heights(&project);
        assert!(first.iter().any(|h| *h > 5.0), "the starter recipe makes hills");
        let control = std::fs::read(dir.join("_00_00.control.u32")).unwrap();
        generate(&project, Some("hills"), None, false, false).unwrap();
        assert_eq!(heights(&project), first, "the same recipe and seed, the same land");
        assert_eq!(std::fs::read(dir.join("_00_00.control.u32")).unwrap(), control);
        generate(&project, Some("hills"), Some(99), false, false).unwrap();
        assert_ne!(heights(&project), first, "another seed, other land");

        info(&project, None, false).unwrap();
        for kind in [MapKind::Height, MapKind::Slope, MapKind::Control, MapKind::Texture] {
            picture(&project, None, kind, None, 1024, false).unwrap();
            let file = project.dir.join(format!(".z3d/shots/terrain-hills-{}.png", kind.name()));
            let image = image::open(&file).unwrap();
            assert_eq!((image.width(), image.height()), (256, 256), "one pixel a vertex");
        }

        // Out as metres (r32) and back: exact. Out as 16-bit PNG and back: within a step.
        let now = heights(&project);
        let r32 = project.dir.join("out/h.r32");
        export(&project, None, &r32, ExportMap::Height, false).unwrap();
        let png = project.dir.join("out/h.png");
        export(&project, None, &png, ExportMap::Height, false).unwrap();
        export(&project, None, &project.dir.join("out/c.u32"), ExportMap::Control, false).unwrap();
        export(&project, None, &project.dir.join("out/k.png"), ExportMap::Color, false).unwrap();
        assert!(export(&project, None, &project.dir.join("out/k.jpg"), ExportMap::Color, false).is_err());
        // Flatten it, then import the r32 back over the same place.
        generate(&project, None, None, false, false).unwrap();
        std::fs::write(dir.join(RECIPE_FILE), "size = 256.0\n").unwrap();
        generate(&project, None, None, false, false).unwrap();
        assert!(heights(&project).iter().all(|h| *h == 0.0));
        import(&project, None, &r32, 1.0, 0.0, Some("-128,-128"), None, false).unwrap();
        assert_eq!(heights(&project), now);
        let (lo, hi) = TerrainFolder::load(&dir).unwrap().height_range();
        import(&project, None, &png, hi - lo, lo, Some("-128,-128"), None, false).unwrap();
        for (a, b) in heights(&project).iter().zip(&now) {
            assert!((a - b).abs() <= (hi - lo) / 65535.0 + 1e-3, "{a} {b}");
        }
        let _ = std::fs::remove_dir_all(&project.dir);
    }

    /// In a three.js game the commands on files work in public/terrain/; z3d.toml is left alone
    /// and scatter rules are skipped (they need Z3D's engine), saying so.
    #[test]
    fn offline_commands_in_threejs_games() {
        let project = game("threejs");
        let settings = "engine = \"threejs\"\n";
        std::fs::write(project.dir.join("z3d.toml"), settings).unwrap();
        new(&project, "hills", 128.0, 64, 1.0, false).unwrap();
        let dir = project.dir.join("public/terrain/hills");
        assert!(dir.join(SETTINGS_FILE).is_file() && !project.dir.join("assets").exists());
        assert_eq!(std::fs::read_to_string(project.dir.join("z3d.toml")).unwrap(), settings, "no [terrain] table");
        assert_eq!(find(&project, None).unwrap(), ("terrain/hills".to_string(), dir.clone()));
        let recipe = std::fs::read_to_string(dir.join(RECIPE_FILE)).unwrap();
        std::fs::write(dir.join(RECIPE_FILE), recipe + "\n[[scatter]]\nmesh = \"grass\"\ndensity = 0.5\n").unwrap();
        generate(&project, None, None, true, false).unwrap();
        assert!(heights_in(&dir).iter().any(|h| *h > 5.0));
        info(&project, None, false).unwrap();
        picture(&project, None, MapKind::Texture, None, 256, false).unwrap();
        export(&project, None, &project.dir.join("out/h.r32"), ExportMap::Height, false).unwrap();
        import(&project, None, &project.dir.join("out/h.r32"), 1.0, 0.0, Some("-64,-64"), None, false).unwrap();
        let _ = std::fs::remove_dir_all(&project.dir);
    }

    fn heights_in(dir: &Path) -> Vec<f32> {
        TerrainFolder::load(dir).unwrap().to_grid().unwrap().height
    }

    #[test]
    fn terrain_commands_parse() {
        use clap::Parser;
        for line in [
            "z3d terrain",
            "z3d terrain raise -20,30 --size 15 --strength 2",
            "z3d terrain raise -20,30 --to -10,40 --to 10,-5 --falloff 1 --brush hill1",
            "z3d terrain lower 5,5 --json",
            "z3d terrain flatten 0,0 --height -2.5",
            "z3d terrain slope -50,0 --to 50,4,0 --size 8",
            "z3d terrain paint 10,10 --texture 2 --mode spray --uv-angle 45 --uv-scale -20",
            "z3d terrain color 3,3 --color 0.6,0.5,0.4 --on-texture 1",
            "z3d terrain wetness 3,3 --wetness 0.8 --slope 0,10",
            "z3d terrain hole 0,0 --size 4",
            "z3d terrain nav 0,0 --erase",
            "z3d terrain region add 300,0",
            "z3d terrain at -12,4 --terrain hills",
            "z3d terrain new hills --size 1024 --region-size 512",
            "z3d terrain generate hills --seed 4",
            "z3d terrain import height.r16 --scale 400 --offset -20",
            "z3d terrain export out.png --map color",
            "z3d terrain map slope --out slope.png",
        ] {
            let words: Vec<&str> = line.split_whitespace().collect();
            if let Err(e) = crate::Cli::try_parse_from(&words) {
                panic!("{line}: {e}");
            }
        }
        // Every flag after a negative place is read as a flag, not as a place.
        let cli = crate::Cli::try_parse_from(["z3d", "terrain", "raise", "-20,30", "--to", "-4,5", "--size", "15", "--no-new-regions"]).unwrap();
        let crate::Command::Terrain { action: Some(crate::TerrainCommand::Raise { brush, no_new_regions }), .. } = cli.command else { panic!("raise") };
        assert_eq!((brush.at.as_str(), brush.to.clone(), brush.size, no_new_regions), ("-20,30", vec!["-4,5".to_string()], Some(15.0), true));
        let cli = crate::Cli::try_parse_from(["z3d", "terrain", "paint", "-10,10", "--texture", "2", "--uv-scale", "-20", "--size", "3"]).unwrap();
        let crate::Command::Terrain { action: Some(crate::TerrainCommand::Paint { texture, uv_scale, brush, .. }), .. } = cli.command else { panic!("paint") };
        assert_eq!((texture, uv_scale, brush.size), (2, Some(-20.0), Some(3.0)));
        let cli = crate::Cli::try_parse_from(["z3d", "terrain", "color", "-1,1", "--color", "1,0,0", "--erase"]).unwrap();
        let crate::Command::Terrain { action: Some(crate::TerrainCommand::Color { color, erase, .. }), .. } = cli.command else { panic!("color") };
        assert_eq!((color.as_deref(), erase), (Some("1,0,0"), true));
    }
}
