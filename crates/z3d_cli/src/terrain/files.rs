//! A terrain's folder, read and written by z3d without the engine (the CLI doesn't depend on
//! it): `terrain.toml` and each region's height, control and colour files, in the format the
//! engine and the three.js port read (`crates/z3d_engine/src/terrain/FORMAT.md`). z3d changes
//! only `version`, `region_size`, `vertex_spacing`, `regions` and `[files]` in `terrain.toml`,
//! keeping the rest as written; other region files (the instancer's) are left alone, and
//! deleted with their region.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::engine::Result;

pub const SETTINGS_FILE: &str = "terrain.toml";
/// The format version z3d writes (the engine's `FORMAT_VERSION`).
pub const FORMAT_VERSION: i64 = 2;
/// `[files]`' keys, in the order of [`region_files`].
pub const FILE_MAPS: [&str; 4] = ["height", "control", "color", "instances"];
pub const RECIPE_FILE: &str = "recipe.toml";
/// Region sizes the format allows.
pub const REGION_SIZES: [u32; 6] = [64, 128, 256, 512, 1024, 2048];
/// What a new pixel holds: the autoshader on; white with no roughness change.
pub const CONTROL_DEFAULT: u32 = 1;
pub const COLOR_DEFAULT: [u8; 4] = [255, 255, 255, 128];

/// A region location (X, Z), -16 to 15 on each axis.
pub type Location = (i32, i32);

/// A location as region files are named: `_00_00`, `-01_02`.
pub fn location_name(l: Location) -> String {
    let axis = |v: i32| if v >= 0 { format!("_{v:02}") } else { format!("-{:02}", -v) };
    format!("{}{}", axis(l.0), axis(l.1))
}

/// A location name back to its location.
pub fn parse_location(text: &str) -> Option<Location> {
    if text.len() != 6 || !text.is_ascii() {
        return None;
    }
    let axis = |s: &str| -> Option<i32> {
        let v: i32 = s[1..].parse().ok().filter(|_| s[1..].bytes().all(|b| b.is_ascii_digit()))?;
        match s.as_bytes()[0] {
            b'_' => Some(v),
            b'-' if v > 0 => Some(-v),
            _ => None,
        }
    };
    let l = (axis(&text[..3])?, axis(&text[3..])?);
    in_grid(l).then_some(l)
}

pub fn in_grid(l: Location) -> bool {
    (-16..16).contains(&l.0) && (-16..16).contains(&l.1)
}

/// The files of a region: heights, control, colour, and the instancer's instances.
pub fn region_files(l: Location) -> [String; 4] {
    let n = location_name(l);
    [format!("{n}.height.r32"), format!("{n}.control.u32"), format!("{n}.color.png"), format!("{n}.instances.bin")]
}

/// One region's maps, row by row from -Z, each row from -X.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub height: Vec<f32>,
    pub control: Vec<u32>,
    pub color: Vec<[u8; 4]>,
    /// Changed since it was read.
    pub modified: bool,
}

impl Region {
    pub fn blank(size: u32) -> Region {
        let n = (size * size) as usize;
        Region { height: vec![0.0; n], control: vec![CONTROL_DEFAULT; n], color: vec![COLOR_DEFAULT; n], modified: true }
    }
}

/// A terrain's folder.
pub struct TerrainFolder {
    pub dir: PathBuf,
    /// `terrain.toml` as written, and as read.
    pub text: String,
    pub settings: toml::Table,
    pub region_size: u32,
    pub spacing: f32,
    pub regions: BTreeMap<Location, Region>,
    removed: Vec<Location>,
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
    }
}

impl TerrainFolder {
    /// A new, empty terrain (nothing written until [`TerrainFolder::save`]).
    pub fn create(dir: &Path, region_size: u32, spacing: f32) -> Result<TerrainFolder> {
        if !REGION_SIZES.contains(&region_size) {
            return Err(format!("The region size is 64, 128, 256, 512, 1024 or 2048, not {region_size}."));
        }
        if !(spacing > 0.0 && spacing.is_finite()) {
            return Err("The vertex spacing must be more than 0.".into());
        }
        let text = format!(
            "# A Z3D terrain (format: z3d_engine/src/terrain/FORMAT.md). `z3d terrain generate` remakes it\n# from recipe.toml; `z3d terrain` edits it in the running game.\nversion = {FORMAT_VERSION}\nregion_size = {region_size}\nvertex_spacing = {spacing:?}\nregions = []\n"
        );
        let settings = text.parse::<toml::Table>().map_err(|e| e.to_string())?;
        Ok(TerrainFolder { dir: dir.to_path_buf(), text, settings, region_size, spacing, regions: BTreeMap::new(), removed: Vec::new() })
    }

    /// Reads a terrain's folder.
    pub fn load(dir: &Path) -> Result<TerrainFolder> {
        let path = dir.join(SETTINGS_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let settings: toml::Table = text.parse().map_err(|e: toml::de::Error| format!("{}: {}", path.display(), e.message()))?;
        let region_size = settings.get("region_size").and_then(toml::Value::as_integer).unwrap_or(256) as u32;
        if !REGION_SIZES.contains(&region_size) {
            return Err(format!("{}: region_size is {region_size}; it's 64, 128, 256, 512, 1024 or 2048", path.display()));
        }
        let spacing = settings.get("vertex_spacing").and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(1.0) as f32;
        let mut folder = TerrainFolder { dir: dir.to_path_buf(), text, settings, region_size, spacing, regions: BTreeMap::new(), removed: Vec::new() };
        let names: Vec<String> = folder.settings.get("regions").and_then(toml::Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        let n = (region_size * region_size) as usize;
        for name in names {
            let location = parse_location(&name).ok_or_else(|| format!("{}: \"{name}\" isn't a region location", path.display()))?;
            let [h, c, k, _] = region_files(location);
            let mut region = Region::blank(region_size);
            region.modified = false;
            // Only the files [files] lists (every one without it: version 1).
            let read = |map: &str, file: &str| -> Result<Option<Vec<u8>>> { if folder.listed(map, &name) { read_optional(&dir.join(file)) } else { Ok(None) } };
            if let Some(bytes) = read("height", &h)? {
                if bytes.len() != n * 4 {
                    return Err(format!("{h} is {} bytes; a {region_size}×{region_size} region's is {}", bytes.len(), n * 4));
                }
                region.height = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            }
            if let Some(bytes) = read("control", &c)? {
                if bytes.len() != n * 4 {
                    return Err(format!("{c} is {} bytes; a {region_size}×{region_size} region's is {}", bytes.len(), n * 4));
                }
                region.control = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
            }
            if let Some(bytes) = read("color", &k)? {
                let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| format!("{k}: {e}"))?;
                if image.width() != region_size || image.height() != region_size {
                    return Err(format!("{k} is {}×{}; the regions are {region_size}×{region_size}", image.width(), image.height()));
                }
                let alpha = image.color().has_alpha();
                region.color = image.to_rgba8().pixels().map(|p| if alpha { p.0 } else { [p.0[0], p.0[1], p.0[2], 128] }).collect();
            }
            folder.regions.insert(location, region);
        }
        Ok(folder)
    }

    /// Whether `[files]` lists the region `name` for `map` (`height`, `control`, `color`,
    /// `instances`); true for every file when there's no `[files]` (version 1 files).
    pub fn listed(&self, map: &str, name: &str) -> bool {
        match self.settings.get("files").and_then(toml::Value::as_table) {
            None => true,
            Some(files) => files.get(map).and_then(toml::Value::as_array).is_some_and(|list| list.iter().any(|v| v.as_str() == Some(name))),
        }
    }

    /// Whether a region has an instances file (listed in `[files]` and there).
    pub fn has_instances(&self, l: Location) -> bool {
        self.listed("instances", &location_name(l)) && self.dir.join(&region_files(l)[3]).is_file()
    }

    /// Metres across a region.
    pub fn region_metres(&self) -> f32 {
        self.region_size as f32 * self.spacing
    }

    /// A region, added blank if it isn't there.
    pub fn region_mut(&mut self, l: Location) -> &mut Region {
        self.removed.retain(|r| *r != l);
        let size = self.region_size;
        self.regions.entry(l).or_insert_with(|| Region::blank(size))
    }

    /// Removes a region; its files go on save.
    pub fn remove(&mut self, l: Location) {
        if self.regions.remove(&l).is_some() {
            self.removed.push(l);
        }
    }

    /// The vertex grid rectangle the regions cover: its first pixel and size.
    pub fn bounds(&self) -> Option<((i32, i32), (u32, u32))> {
        let mut keys = self.regions.keys();
        let first = *keys.next()?;
        let (mut lo, mut hi) = (first, first);
        for &(x, z) in keys {
            lo = (lo.0.min(x), lo.1.min(z));
            hi = (hi.0.max(x), hi.1.max(z));
        }
        let s = self.region_size as i32;
        Some(((lo.0 * s, lo.1 * s), (((hi.0 - lo.0 + 1) * s) as u32, ((hi.1 - lo.1 + 1) * s) as u32)))
    }

    /// The lowest and highest height.
    pub fn height_range(&self) -> (f32, f32) {
        let mut range = (f32::MAX, f32::MIN);
        for h in self.regions.values().flat_map(|r| &r.height).filter(|h| h.is_finite()) {
            range = (range.0.min(*h), range.1.max(*h));
        }
        if range.0 > range.1 { (0.0, 0.0) } else { range }
    }

    /// Every region's maps as one grid over their rectangle (empty where there's no region).
    pub fn to_grid(&self) -> Option<Grid> {
        let (start, size) = self.bounds()?;
        let mut grid = Grid::new(start, (size.0 as usize, size.1 as usize), self.spacing);
        let s = self.region_size as i32;
        for (&(rx, rz), region) in &self.regions {
            for pz in 0..s {
                for px in 0..s {
                    let i = (pz * s + px) as usize;
                    let gx = (rx * s + px - start.0) as usize;
                    let gz = (rz * s + pz - start.1) as usize;
                    let g = gz * grid.width + gx;
                    grid.height[g] = region.height[i];
                    grid.control[g] = region.control[i];
                    grid.color[g] = region.color[i];
                    grid.present[g] = true;
                }
            }
        }
        Some(grid)
    }

    /// Writes a grid's maps into the regions it covers (adding them), marking them modified.
    /// Pixels outside the grid keep what they had.
    pub fn write_grid(&mut self, grid: &Grid, color: bool) {
        let s = self.region_size as i32;
        let (x0, z0) = grid.start;
        let (x1, z1) = (x0 + grid.width as i32 - 1, z0 + grid.depth as i32 - 1);
        for rz in z0.div_euclid(s)..=z1.div_euclid(s) {
            for rx in x0.div_euclid(s)..=x1.div_euclid(s) {
                if !in_grid((rx, rz)) {
                    continue;
                }
                let region = self.region_mut((rx, rz));
                region.modified = true;
                for pz in 0..s {
                    for px in 0..s {
                        let (gx, gz) = (rx * s + px - x0, rz * s + pz - z0);
                        if gx < 0 || gz < 0 || gx >= grid.width as i32 || gz >= grid.depth as i32 {
                            continue;
                        }
                        let g = gz as usize * grid.width + gx as usize;
                        let i = (pz * s + px) as usize;
                        region.height[i] = grid.height[g];
                        region.control[i] = grid.control[g];
                        if color {
                            region.color[i] = grid.color[g];
                        }
                    }
                }
            }
        }
    }

    /// Writes `terrain.toml` (its version, region list, size, spacing and `[files]`; the rest as
    /// it was) and the changed regions' files, and deletes removed regions' files. A colour map
    /// that's all default gets no file.
    pub fn save(&mut self) -> Result<Vec<Location>> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("Couldn't make {}: {e}", self.dir.display()))?;
        let write = |name: &str, bytes: &[u8]| -> Result<()> {
            let path = self.dir.join(name);
            std::fs::write(&path, bytes).map_err(|e| format!("Couldn't write {}: {e}", path.display()))
        };
        let mut written = Vec::new();
        for (&l, region) in &self.regions {
            if !region.modified {
                continue;
            }
            let [h, c, k, _] = region_files(l);
            write(&h, &region.height.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())?;
            write(&c, &region.control.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())?;
            if region.color.iter().all(|c| *c == COLOR_DEFAULT) {
                let _ = std::fs::remove_file(self.dir.join(&k));
            } else {
                let pixels: Vec<u8> = region.color.iter().flatten().copied().collect();
                write(&k, &png_rgba(self.region_size, self.region_size, pixels)?)?;
            }
            written.push(l);
        }
        for l in self.removed.drain(..) {
            for name in region_files(l) {
                let _ = std::fs::remove_file(self.dir.join(name));
            }
        }
        let mut doc: toml_edit::DocumentMut = self.text.parse().map_err(|e| format!("{SETTINGS_FILE}: {e}"))?;
        doc["version"] = toml_edit::value(FORMAT_VERSION);
        doc["region_size"] = toml_edit::value(self.region_size as i64);
        doc["vertex_spacing"] = toml_edit::value(self.spacing as f64);
        let mut list = toml_edit::Array::new();
        for &l in self.regions.keys() {
            list.push(location_name(l));
        }
        doc["regions"] = toml_edit::value(list);
        // Which files each region has, so readers (a web game above all) ask only for those.
        let mut files = toml_edit::Table::new();
        files.decor_mut().set_prefix("\n# The files each region has (z3d writes this): readers load only these.\n");
        for (i, map) in FILE_MAPS.iter().enumerate() {
            let mut list = toml_edit::Array::new();
            for &l in self.regions.keys() {
                if self.dir.join(&region_files(l)[i]).is_file() {
                    list.push(location_name(l));
                }
            }
            files[*map] = toml_edit::value(list);
        }
        let keep = doc.get("files").and_then(toml_edit::Item::as_table).map(|t| (t.position(), t.decor().clone()));
        if let Some((position, decor)) = keep {
            files.set_position(position);
            *files.decor_mut() = decor;
        }
        doc["files"] = toml_edit::Item::Table(files);
        self.text = doc.to_string();
        write(SETTINGS_FILE, self.text.as_bytes())?;
        self.settings = self.text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        for region in self.regions.values_mut() {
            region.modified = false;
        }
        Ok(written)
    }

    /// The material settings the autoshader uses: on, slope, height reduction, base (slopes)
    /// and overlay (flat) texture.
    pub fn auto_shader(&self) -> AutoShader {
        let m = self.settings.get("material").and_then(toml::Value::as_table);
        let f = |k: &str, d: f64| m.and_then(|m| m.get(k)).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(d) as f32;
        let i = |k: &str, d: i64| m.and_then(|m| m.get(k)).and_then(toml::Value::as_integer).unwrap_or(d) as u32;
        AutoShader {
            on: m.and_then(|m| m.get("auto_shader")).and_then(toml::Value::as_bool).unwrap_or(true),
            slope: f("auto_slope", 1.0),
            height_reduction: f("auto_height_reduction", 0.1),
            base: i("auto_base_texture", 0),
            overlay: i("auto_overlay_texture", 1),
        }
    }

    /// The ground textures' names, by id (z3d's built-in four when terrain.toml has none).
    pub fn texture_names(&self) -> Vec<String> {
        let list = self.settings.get("textures").and_then(toml::Value::as_array);
        match list {
            Some(list) if !list.is_empty() => {
                list.iter().enumerate().map(|(i, t)| t.get("name").and_then(toml::Value::as_str).filter(|n| !n.is_empty()).map_or(format!("texture {i}"), str::to_string)).collect()
            }
            _ => BUILT_IN_TEXTURES.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Whether terrain.toml lists its own textures (else z3d's built-in ones are drawn).
    pub fn has_textures(&self) -> bool {
        self.settings.get("textures").and_then(toml::Value::as_array).is_some_and(|l| !l.is_empty())
    }
}

/// z3d's procedural ground textures, drawn when terrain.toml lists none.
pub const BUILT_IN_TEXTURES: [&str; 4] = ["rock", "grass", "dirt", "snow"];

/// The material's autoshader settings.
#[derive(Clone, Copy, Debug)]
pub struct AutoShader {
    pub on: bool,
    pub slope: f32,
    pub height_reduction: f32,
    pub base: u32,
    pub overlay: u32,
}

impl AutoShader {
    /// The blend from base (slopes) to overlay (flat), as the shader works it out from the
    /// normal's up part and the height.
    pub fn blend(&self, normal_y: f32, height: f32) -> f32 {
        ((self.slope * 2.0 * (normal_y - 1.0) + 1.0) - self.height_reduction * 0.01 * height).clamp(0.0, 1.0)
    }
}

/// A rectangle of the terrain's maps, one pixel a vertex, `spacing` metres apart.
#[derive(Clone, Debug)]
pub struct Grid {
    /// The vertex grid position of the first pixel (its world position over the spacing).
    pub start: (i32, i32),
    pub width: usize,
    pub depth: usize,
    pub spacing: f32,
    pub height: Vec<f32>,
    pub control: Vec<u32>,
    pub color: Vec<[u8; 4]>,
    /// Whether a region is there.
    pub present: Vec<bool>,
}

impl Grid {
    pub fn new(start: (i32, i32), size: (usize, usize), spacing: f32) -> Grid {
        let n = size.0 * size.1;
        Grid { start, width: size.0, depth: size.1, spacing, height: vec![0.0; n], control: vec![CONTROL_DEFAULT; n], color: vec![COLOR_DEFAULT; n], present: vec![false; n] }
    }
    /// A pixel's world X and Z.
    pub fn world(&self, x: usize, z: usize) -> (f32, f32) {
        ((self.start.0 + x as i32) as f32 * self.spacing, (self.start.1 + z as i32) as f32 * self.spacing)
    }
    /// The pixel at a world X and Z (clamped to the grid).
    pub fn pixel(&self, wx: f32, wz: f32) -> (usize, usize) {
        let x = ((wx / self.spacing).floor() as i32 - self.start.0).clamp(0, self.width as i32 - 1);
        let z = ((wz / self.spacing).floor() as i32 - self.start.1).clamp(0, self.depth as i32 - 1);
        (x as usize, z as usize)
    }
    pub fn index(&self, x: usize, z: usize) -> usize {
        z * self.width + x
    }
    /// The height at a pixel, clamped to the grid's edge.
    pub fn h(&self, x: i64, z: i64) -> f32 {
        let x = x.clamp(0, self.width as i64 - 1) as usize;
        let z = z.clamp(0, self.depth as i64 - 1) as usize;
        self.height[z * self.width + x]
    }
    /// The height between pixels, blended from the four around (pixel units).
    pub fn sample(&self, x: f32, z: f32) -> f32 {
        let (x0, z0) = (x.floor(), z.floor());
        let (fx, fz) = (x - x0, z - z0);
        let (x0, z0) = (x0 as i64, z0 as i64);
        let a = self.h(x0, z0) + (self.h(x0 + 1, z0) - self.h(x0, z0)) * fx;
        let b = self.h(x0, z0 + 1) + (self.h(x0 + 1, z0 + 1) - self.h(x0, z0 + 1)) * fx;
        a + (b - a) * fz
    }
    /// The ground's normal at a pixel (from its neighbours' heights).
    pub fn normal(&self, x: usize, z: usize) -> [f32; 3] {
        let (x, z) = (x as i64, z as i64);
        let dx = (self.h(x + 1, z) - self.h(x - 1, z)) / (2.0 * self.spacing);
        let dz = (self.h(x, z + 1) - self.h(x, z - 1)) / (2.0 * self.spacing);
        let len = (dx * dx + 1.0 + dz * dz).sqrt();
        [-dx / len, 1.0 / len, -dz / len]
    }
    /// The slope at a pixel in degrees (0 flat, 90 a wall).
    pub fn slope(&self, x: usize, z: usize) -> f32 {
        let n = self.normal(x, z);
        n[1].clamp(-1.0, 1.0).acos().to_degrees()
    }
}

/// An RGBA PNG's bytes.
pub fn png_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Result<Vec<u8>> {
    let buffer = image::RgbaImage::from_raw(width, height, pixels).ok_or("the image's size doesn't match its pixels")?;
    let mut out = std::io::Cursor::new(Vec::new());
    buffer.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Reads a heightmap file by extension: `r16`/`raw` and `png` normalised (0-1), `r32` real
/// heights. Raw files are square unless a size is given.
pub fn read_heightmap(bytes: &[u8], extension: &str, size: Option<(u32, u32)>) -> Result<(u32, u32, Vec<f32>)> {
    let raw_size = |count: usize| -> Result<(u32, u32)> {
        if let Some((w, h)) = size {
            if (w as usize) * (h as usize) != count {
                return Err(format!("The file has {count} values, not {w}×{h}."));
            }
            return Ok((w, h));
        }
        let side = (count as f64).sqrt().round() as usize;
        if side * side != count {
            return Err(format!("A raw heightmap of {count} values isn't square: give its size with --raw-size WxH."));
        }
        Ok((side as u32, side as u32))
    };
    match extension.to_ascii_lowercase().as_str() {
        "r16" | "raw" => {
            let (w, h) = raw_size(bytes.len() / 2)?;
            Ok((w, h, bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b) as f32 / 65535.0).collect()))
        }
        "r32" => {
            let (w, h) = raw_size(bytes.len() / 4)?;
            Ok((w, h, bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()))
        }
        "png" => {
            let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            let luma = image.to_luma16();
            Ok((luma.width(), luma.height(), luma.pixels().map(|p| p.0[0] as f32 / 65535.0).collect()))
        }
        "exr" => Err("EXR isn't supported: export R32 (raw 32-bit float) or 16-bit PNG/R16 instead.".into()),
        other => Err(format!("Heightmaps are .r16, .raw, .r32 or .png, not .{other}.")),
    }
}

/// Writes a heightmap by extension; normalised formats spread `range` over their values.
pub fn write_heightmap(width: u32, height: u32, data: &[f32], extension: &str, range: (f32, f32)) -> Result<Vec<u8>> {
    let span = if range.1 > range.0 { range.1 - range.0 } else { 1.0 };
    let norm = |h: f32| -> u16 { if h.is_finite() { ((h - range.0) / span * 65535.0).round().clamp(0.0, 65535.0) as u16 } else { 0 } };
    match extension.to_ascii_lowercase().as_str() {
        "r16" | "raw" => Ok(data.iter().flat_map(|&h| norm(h).to_le_bytes()).collect()),
        "r32" => Ok(data.iter().flat_map(|h| h.to_le_bytes()).collect()),
        "png" => {
            let pixels: Vec<u16> = data.iter().map(|&h| norm(h)).collect();
            let buffer = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(width, height, pixels).ok_or("the image's size doesn't match its pixels")?;
            let mut out = std::io::Cursor::new(Vec::new());
            buffer.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            Ok(out.into_inner())
        }
        other => Err(format!("Heightmaps are written as .r16, .raw, .r32 or .png, not .{other}.")),
    }
}

/// The control map's packed fields (FORMAT.md): base, overlay, blend (0-1), hole, navigation,
/// autoshader.
pub fn control_fields(c: u32) -> (u32, u32, f32, bool, bool, bool) {
    (c >> 27 & 0x1F, c >> 22 & 0x1F, (c >> 14 & 0xFF) as f32 / 255.0, c >> 2 & 1 == 1, c >> 1 & 1 == 1, c & 1 == 1)
}

/// A control pixel with new textures and blend (and the autoshader as given), keeping its
/// UV angle and scale, hole and navigation bits.
pub fn control_with_textures(c: u32, base: u32, overlay: u32, blend: f32, auto: bool) -> u32 {
    let keep = c & ((0xF << 10) | (0x7 << 7) | (1 << 2) | (1 << 1));
    let b = (blend * 255.0).round().clamp(0.0, 255.0) as u32;
    keep | (base & 0x1F) << 27 | (overlay & 0x1F) << 22 | b << 14 | auto as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_names_match_the_engines() {
        assert_eq!(location_name((-1, 2)), "-01_02");
        assert_eq!(location_name((15, -16)), "_15-16");
        for x in -16..16 {
            for z in -16..16 {
                assert_eq!(parse_location(&location_name((x, z))), Some((x, z)));
            }
        }
        assert_eq!(parse_location("_16_00"), None);
        assert_eq!(parse_location("-00_00"), None);
    }

    #[test]
    fn control_fields_pack_as_the_format_says() {
        let c = control_with_textures(0b1110, 5, 9, 0.5, false);
        assert_eq!(control_fields(c), (5, 9, 128.0 / 255.0, true, true, false));
        assert_eq!(c & 0b110, 0b110, "hole and navigation kept");
    }

    #[test]
    fn folders_round_trip_and_keep_other_settings() {
        let dir = std::env::temp_dir().join(format!("z3d-terrain-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut t = TerrainFolder::create(&dir, 64, 0.5).unwrap();
        t.text.push_str("\n[material]\nground_level = -2.0\n");
        t.region_mut((0, 0)).height[5] = 7.5;
        t.region_mut((-1, 0)).control[3] = 0xF800_0000;
        t.region_mut((-1, 0)).color[1] = [1, 2, 3, 4];
        t.save().unwrap();
        // Files the CLI doesn't know about (the instancer's) are kept, and deleted with the region.
        std::fs::write(dir.join("-01_00.instances.bin"), b"x").unwrap();
        let mut back = TerrainFolder::load(&dir).unwrap();
        assert_eq!((back.region_size, back.spacing), (64, 0.5));
        assert_eq!(back.regions[&(0, 0)].height[5], 7.5);
        assert_eq!(back.regions[&(-1, 0)].control[3], 0xF800_0000);
        assert_eq!(back.regions[&(-1, 0)].color[1], [1, 2, 3, 4]);
        assert!(back.text.contains("ground_level = -2.0"));
        assert_eq!(back.bounds(), Some(((-64, 0), (128, 64))));
        assert_eq!(back.height_range(), (0.0, 7.5));
        let grid = back.to_grid().unwrap();
        assert_eq!(grid.height[grid.index(64 + 5, 0)], 7.5);
        // [files] lists what's there; a blank colour map has no file.
        assert!(back.text.contains("version = 2"));
        assert!(!dir.join("_00_00.color.png").exists());
        assert!(back.listed("color", "-01_00") && !back.listed("color", "_00_00") && !back.listed("instances", "-01_00"));
        back.region_mut((0, 0)).height[6] = 1.0;
        back.save().unwrap();
        assert!(back.listed("instances", "-01_00") && back.has_instances((-1, 0)), "the instancer's file, found on saving");
        assert_eq!(back.text.matches("[files]").count(), 1);
        // Files [files] doesn't list aren't read (the map holds its default).
        let text = back.text.replace("color = [\"-01_00\"]", "color = []");
        std::fs::write(dir.join(SETTINGS_FILE), text).unwrap();
        assert_eq!(TerrainFolder::load(&dir).unwrap().regions[&(-1, 0)].color[1], COLOR_DEFAULT);
        // An old terrain.toml without [files]: every file is tried.
        std::fs::write(dir.join(SETTINGS_FILE), "version = 1\nregion_size = 64\nvertex_spacing = 0.5\nregions = [\"_00_00\", \"-01_00\"]\n").unwrap();
        let mut back = TerrainFolder::load(&dir).unwrap();
        assert_eq!(back.regions[&(-1, 0)].color[1], [1, 2, 3, 4]);
        back.remove((-1, 0));
        back.save().unwrap();
        assert!(!dir.join("-01_00.height.r32").exists() && !dir.join("-01_00.instances.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heightmaps_round_trip() {
        let data: Vec<f32> = (0..16).map(|i| i as f32).collect();
        let r32 = write_heightmap(4, 4, &data, "r32", (0.0, 15.0)).unwrap();
        assert_eq!(read_heightmap(&r32, "r32", None).unwrap(), (4, 4, data.clone()));
        for ext in ["r16", "png"] {
            let bytes = write_heightmap(4, 4, &data, ext, (0.0, 15.0)).unwrap();
            let (w, h, back) = read_heightmap(&bytes, ext, None).unwrap();
            assert_eq!((w, h), (4, 4));
            for (a, b) in data.iter().zip(back) {
                assert!((a / 15.0 - b).abs() < 1e-4, "{ext}");
            }
        }
        assert!(read_heightmap(&[0; 6], "r16", None).unwrap_err().contains("square"));
    }
}
