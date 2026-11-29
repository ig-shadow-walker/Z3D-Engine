//! The terrain's files (see FORMAT.md): `terrain.toml` and up to four files per region, read as a
//! Bevy asset and written back by [`save`]. Godot's `.res` files are Terrain3D's own; this
//! format is z3d's, kept plain so other engines (the three.js port) read the same files.

use std::collections::HashMap;
use std::path::Path;

use bevy::asset::io::{AssetReaderError, Reader};
use bevy::asset::{AssetLoader, LoadContext, ReadAssetBytesError};
use bevy::math::IVec2;
use bevy::reflect::TypePath;

use super::data::{COLOR_DEFAULT, Region, TerrainData};
use super::instancer::instances_file;
use super::settings::{FORMAT_VERSION, RegionFiles, TerrainSettings};

/// The settings file's name in a terrain's folder.
pub const SETTINGS_FILE: &str = "terrain.toml";

/// A region location as Terrain3D writes it in file names: each axis as `_NN` when 0 or more,
/// `-NN` below (so (-1, 2) is `-01_02`).
pub fn location_to_string(location: IVec2) -> String {
    let axis = |v: i32| if v >= 0 { format!("_{v:02}") } else { format!("-{:02}", -v) };
    format!("{}{}", axis(location.x), axis(location.y))
}

/// A location string back to its location (`None` when it isn't one, or is outside -16..15).
pub fn string_to_location(text: &str) -> Option<IVec2> {
    if text.len() != 6 || !text.is_ascii() {
        return None;
    }
    let axis = |s: &str| -> Option<i32> {
        let digits = &s[1..];
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v: i32 = digits.parse().ok()?;
        match s.as_bytes()[0] {
            b'_' => Some(v),
            b'-' if v > 0 => Some(-v),
            _ => None,
        }
    };
    let location = IVec2::new(axis(&text[..3])?, axis(&text[3..])?);
    TerrainData::region_map_index(location).map(|_| location)
}

/// A region's three files, by map: heights, control, colour.
pub fn region_files(location: IVec2) -> [String; 3] {
    let name = location_to_string(location);
    [format!("{name}.height.r32"), format!("{name}.control.u32"), format!("{name}.color.png")]
}

/// The files to read for a region: the ones `[files]` lists for it, or all four when the
/// settings have no `[files]` (version 1), with the map each holds.
pub fn files_to_read(settings: &TerrainSettings, location: IVec2) -> Vec<String> {
    let name = location_to_string(location);
    let [h, c, k] = region_files(location);
    [("height", h), ("control", c), ("color", k), ("instances", instances_file(location))]
        .into_iter()
        .filter(|(map, _)| settings.files.as_ref().is_none_or(|f| f.has(map, &name)))
        .map(|(_, file)| file)
        .collect()
}

fn floats_le(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}
fn u32s_le(bytes: &[u8]) -> Vec<u32> {
    bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}

/// A region from its files' bytes (each may be missing: that map is the default).
pub fn decode_region(location: IVec2, size: u32, height: Option<&[u8]>, control: Option<&[u8]>, color: Option<&[u8]>) -> Result<Region, String> {
    let name = location_to_string(location);
    let n = (size * size) as usize;
    let mut region = Region::blank(location, size);
    if let Some(bytes) = height {
        if bytes.len() != n * 4 {
            return Err(format!("{name}.height.r32 is {} bytes; a {size}×{size} region's is {}", bytes.len(), n * 4));
        }
        region.height = floats_le(bytes);
    }
    if let Some(bytes) = control {
        if bytes.len() != n * 4 {
            return Err(format!("{name}.control.u32 is {} bytes; a {size}×{size} region's is {}", bytes.len(), n * 4));
        }
        region.control = u32s_le(bytes);
    }
    if let Some(bytes) = color {
        let image = super::io::read_color_png(bytes).map_err(|e| format!("{name}.color.png: {e}"))?;
        if image.width != size || image.height != size {
            return Err(format!("{name}.color.png is {}×{}; the regions are {size}×{size}", image.width, image.height));
        }
        region.color = image.data;
    }
    region.calc_height_range();
    region.modified = false;
    Ok(region)
}

/// A region's three files' bytes.
pub fn encode_region(region: &Region) -> Result<[Vec<u8>; 3], String> {
    let height = region.height.iter().flat_map(|h| h.to_le_bytes()).collect();
    let control = region.control.iter().flat_map(|c| c.to_le_bytes()).collect();
    let color = super::io::write_color_png(&super::io::MapImage { width: region.size, height: region.size, data: region.color.clone() })?;
    Ok([height, control, color])
}

/// A terrain from `terrain.toml`'s text and its region files (`read` gives a file's bytes by its
/// name in the terrain's folder, `None` when it isn't there). Only the files `[files]` lists are
/// asked for (all of them without it).
pub fn from_files(text: &str, mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>, String>) -> Result<TerrainData, String> {
    let settings = TerrainSettings::parse(text).map_err(|e| format!("{SETTINGS_FILE}: {e}"))?;
    let locations: Vec<IVec2> = settings.regions.iter().filter_map(|r| string_to_location(r)).collect();
    let wanted: Vec<Vec<String>> = locations.iter().map(|l| files_to_read(&settings, *l)).collect();
    let mut data = TerrainData::new(settings);
    for (location, wanted) in locations.into_iter().zip(wanted) {
        let mut get = |file: String| -> Result<Option<Vec<u8>>, String> { if wanted.contains(&file) { read(&file) } else { Ok(None) } };
        let [h, c, k] = region_files(location);
        let (h, c, k) = (get(h)?, get(c)?, get(k)?);
        let mut region = decode_region(location, data.region_size(), h.as_deref(), c.as_deref(), k.as_deref())?;
        let instances = instances_file(location);
        if let Some(bytes) = get(instances.clone())? {
            region.instances = super::instancer::decode_instances(&bytes, data.region_size()).map_err(|e| format!("{instances}: {e}"))?;
        }
        data.add_region(region)?;
    }
    data.clear_modified();
    Ok(data)
}

/// Writes a terrain to its folder: `terrain.toml`, the files of every region (or with
/// `only_modified`, those changed since loading), and deletes removed regions' files. A colour
/// map that's all default and an empty instances list get no file; `terrain.toml`'s `[files]`
/// lists the files there are. Marks everything saved.
pub fn save(data: &mut TerrainData, dir: &Path, only_modified: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
    let write = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).map_err(|e| format!("couldn't write {}: {e}", dir.join(name).display()));
    for region in data.regions() {
        if only_modified && !region.modified {
            continue;
        }
        let names = region_files(region.location);
        let blank_color = region.color.iter().all(|c| *c == COLOR_DEFAULT);
        for (i, (name, bytes)) in names.iter().zip(encode_region(region)?).enumerate() {
            if i == 2 && blank_color {
                let _ = std::fs::remove_file(dir.join(name));
            } else {
                write(name, &bytes)?;
            }
        }
        // The instances file only while there are instances.
        let instances = instances_file(region.location);
        match super::instancer::encode_instances(&region.instances) {
            Some(bytes) => write(&instances, &bytes)?,
            None => {
                let _ = std::fs::remove_file(dir.join(&instances));
            }
        }
    }
    for location in data.removed.clone() {
        if !data.has_region(location) {
            for name in region_files(location).into_iter().chain([instances_file(location)]) {
                let _ = std::fs::remove_file(dir.join(name));
            }
        }
    }
    // Which files each region has now, so readers ask only for those.
    let mut files = RegionFiles::default();
    for region in data.regions() {
        let name = location_to_string(region.location);
        let [h, c, k] = region_files(region.location);
        for (list, file) in [(&mut files.height, h), (&mut files.control, c), (&mut files.color, k), (&mut files.instances, instances_file(region.location))] {
            if dir.join(&file).is_file() {
                list.push(name.clone());
            }
        }
    }
    data.settings.files = Some(files);
    data.settings.version = FORMAT_VERSION;
    write(SETTINGS_FILE, data.settings.to_text().as_bytes())?;
    data.clear_modified();
    Ok(())
}

/// Reads a terrain from its folder on disk (tools and tests; games load it as an asset).
pub fn load_dir(dir: &Path) -> Result<TerrainData, String> {
    let text = std::fs::read_to_string(dir.join(SETTINGS_FILE)).map_err(|e| format!("couldn't read {}: {e}", dir.join(SETTINGS_FILE).display()))?;
    from_files(&text, |name| match std::fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("couldn't read {name}: {e}")),
    })
}

/// Loads `terrain.toml` with its region files and textures as a [`TerrainData`]. Every file
/// it reads is a dependency, so changing any of them reloads the terrain while the game runs.
#[derive(Default, TypePath)]
pub struct TerrainLoader;

impl AssetLoader for TerrainLoader {
    type Asset = TerrainData;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<TerrainData, Self::Error> {
        let fail = |e: String| std::io::Error::other(e);
        let path = context.path().clone_owned();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = String::from_utf8(bytes).map_err(|e| fail(format!("{path}: {e}")))?;
        let settings = TerrainSettings::parse(&text).map_err(|e| fail(format!("{path}: {e}")))?;

        // Every region file, read now (the asset reader is async; decoding isn't).
        let mut files: HashMap<String, Option<Vec<u8>>> = HashMap::new();
        // Only the files [files] lists (every region's four without it).
        for name in settings.regions.iter().filter_map(|r| string_to_location(r)).flat_map(|l| files_to_read(&settings, l)) {
            // Beside terrain.toml.
            let file = path.resolve_embed_str(&name).map_err(|e| fail(e.to_string()))?;
            let read = match context.read_asset_bytes(file).await {
                Ok(bytes) => Some(bytes),
                Err(ReadAssetBytesError::AssetReaderError(AssetReaderError::NotFound(_))) => None,
                Err(e) => return Err(fail(format!("{path}: {name}: {e}"))),
            };
            files.insert(name, read);
        }
        let mut data = from_files(&text, |name| Ok(files.remove(name).flatten())).map_err(|e| fail(format!("{path}: {e}")))?;

        // The ground textures, packed into arrays.
        let mut texture_files: HashMap<String, Vec<u8>> = HashMap::new();
        for file in settings.textures.iter().flat_map(|t| [&t.albedo, &t.normal]).filter(|f| !f.is_empty()) {
            if !texture_files.contains_key(file) {
                let bytes = context.read_asset_bytes(file.clone()).await.map_err(|e| fail(format!("{path}: [[textures]] {file}: {e}")))?;
                texture_files.insert(file.clone(), bytes);
            }
        }
        if !settings.textures.is_empty() {
            let (albedo, normal) = super::textures::from_files(&settings, &texture_files, settings.material.texture_filtering).map_err(|e| fail(format!("{path}: {e}")))?;
            data.textures_albedo = Some(context.add_labeled_asset("albedo".to_string(), albedo));
            data.textures_normal = Some(context.add_labeled_asset("normal".to_string(), normal));
        }
        Ok(data)
    }

    fn extensions(&self) -> &[&str] {
        &["terrain.toml"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::control::Control;
    use bevy::math::Vec3;

    #[test]
    fn location_names_are_terrain3ds() {
        assert_eq!(location_to_string(IVec2::new(-1, 2)), "-01_02");
        assert_eq!(location_to_string(IVec2::new(0, 0)), "_00_00");
        assert_eq!(location_to_string(IVec2::new(15, -16)), "_15-16");
        for x in -16..16 {
            for z in -16..16 {
                let l = IVec2::new(x, z);
                assert_eq!(string_to_location(&location_to_string(l)), Some(l));
            }
        }
        for bad in ["_16_00", "-17_00", "-00_00", "+01_00", "_1_000", "_00_0", "_0a_00"] {
            assert_eq!(string_to_location(bad), None, "{bad}");
        }
        assert_eq!(region_files(IVec2::new(-1, 0)), ["-01_00.height.r32".to_string(), "-01_00.control.u32".to_string(), "-01_00.color.png".to_string()]);
    }

    #[test]
    fn files_round_trip() {
        let mut settings = TerrainSettings { region_size: 64, vertex_spacing: 0.5, ..Default::default() };
        settings.material.ground_level = -3.0;
        settings.mesh.lods = 5;
        let mut data = TerrainData::new(settings);
        data.add_region_blank(IVec2::new(0, 0)).unwrap();
        data.add_region_blank(IVec2::new(-1, 3)).unwrap();
        data.set_height(Vec3::new(1.0, 0.0, 2.0), 12.5);
        data.set_height(Vec3::new(-0.5, 0.0, 100.0), -7.25);
        data.set_control(Vec3::new(3.0, 0.0, 3.0), Control::new(5, 6, 0.5, 90.0, 20.0, true, true, false));
        data.set_color(Vec3::new(4.0, 0.0, 4.0), [10, 200, 30, 40]);

        let dir = std::env::temp_dir().join(format!("z3d-terrain-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&mut data, &dir, false).unwrap();
        assert!(dir.join("-01_03.height.r32").is_file());
        let back = load_dir(&dir).unwrap();
        assert_eq!(back.settings, data.settings);
        assert_eq!(back.region_locations(), data.region_locations());
        for (a, b) in back.regions().zip(data.regions()) {
            assert_eq!((a.location, &a.height, &a.control, &a.color), (b.location, &b.height, &b.control, &b.color));
        }
        assert_eq!(back.height(Vec3::new(-0.5, 0.0, 100.0)), -7.25);
        assert_eq!(back.height_range(), Vec2::new(-7.25, 12.5));

        // Removing a region deletes its files on the next save; missing maps load as defaults.
        let mut edited = back;
        edited.remove_region(IVec2::new(-1, 3));
        save(&mut edited, &dir, true).unwrap();
        assert!(!dir.join("-01_03.height.r32").exists());
        std::fs::remove_file(dir.join("_00_00.color.png")).unwrap();
        let again = load_dir(&dir).unwrap();
        assert_eq!(again.region_count(), 1);
        assert_eq!(again.color(Vec3::new(4.0, 0.0, 4.0)), Some(crate::terrain::data::COLOR_DEFAULT));
        // A file of the wrong size is refused, saying which.
        std::fs::write(dir.join("_00_00.height.r32"), [0u8; 12]).unwrap();
        assert!(load_dir(&dir).unwrap_err().contains("_00_00.height.r32"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use bevy::math::Vec2;

    /// `[files]` lists the files each region has; readers ask only for those, and for every
    /// file of a version 1 terrain.toml (no `[files]`).
    #[test]
    fn files_lists_what_is_there() {
        let mut data = TerrainData::new(TerrainSettings { region_size: 64, ..Default::default() });
        data.add_region_blank(IVec2::new(0, 0)).unwrap();
        data.add_region_blank(IVec2::new(-1, 0)).unwrap();
        data.set_color(Vec3::new(4.0, 0.0, 4.0), [10, 200, 30, 40]);
        let dir = std::env::temp_dir().join(format!("z3d-terrain-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&mut data, &dir, false).unwrap();
        let files = data.settings.files.clone().unwrap();
        assert_eq!(data.settings.version, FORMAT_VERSION);
        assert_eq!(files.height, vec!["_00_00".to_string(), "-01_00".to_string()]);
        assert_eq!(files.color, vec!["_00_00".to_string()], "a blank colour map has no file");
        assert!(files.instances.is_empty());
        assert!(!dir.join("-01_00.color.png").exists());

        let text = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        let mut asked = Vec::new();
        let read = |asked: &mut Vec<String>, name: &str| -> Result<Option<Vec<u8>>, String> {
            asked.push(name.to_string());
            Ok(std::fs::read(dir.join(name)).ok())
        };
        let back = from_files(&text, |n| read(&mut asked, n)).unwrap();
        assert_eq!(back.settings, data.settings);
        asked.sort();
        assert_eq!(asked, ["-01_00.control.u32", "-01_00.height.r32", "_00_00.color.png", "_00_00.control.u32", "_00_00.height.r32"]);

        // An old terrain.toml without [files]: every file is tried, missing ones are defaults.
        let old = text.replace("version = 2", "version = 1");
        let old = old.split("[files]").next().unwrap().to_string() + "[mesh]" + text.split("[mesh]").nth(1).unwrap();
        let mut asked = Vec::new();
        let back = from_files(&old, |n| read(&mut asked, n)).unwrap();
        assert_eq!(asked.len(), 8);
        assert_eq!(back.color(Vec3::new(4.0, 0.0, 4.0)), Some([10, 200, 30, 40]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
