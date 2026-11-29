//! Importing and exporting maps as images: heightmaps from other tools in, the terrain's maps
//! out, as Terrain3D's importer and exporter do.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): `Terrain3DData::import_images`, `export_image`,
//! `layered_to_image` and `Terrain3DUtil::load_image`, and `doc/docs/import_export.md`.
//!
//! Heightmap formats (Terrain3D recommends EXR or R16; z3d has no EXR reader, so 32-bit raw
//! takes EXR's place for real heights):
//!
//! - `r16` / `raw`: unsigned 16-bit little-endian values, normalised 0-65535 over a height
//!   range kept elsewhere (the file has no size or range; Terrain3D reads `.raw` as R16 too).
//! - `r32`: 32-bit little-endian floats, real heights in metres (no size in the file).
//! - `png`: greyscale (8 or 16 bit; colour PNGs are read by their luma), normalised 0-1 over
//!   a height range, as R16.
//!
//! Control maps go out and in as `u32` (raw little-endian packed pixels); colour maps as PNG
//! (RGBA, alpha the roughness modifier).

use bevy::math::{IVec2, UVec2, Vec2, Vec3};

use super::control::CONTROL_DEFAULT;
use super::data::{COLOR_DEFAULT, MapType, Region, TerrainData};

/// A rectangle of one map's pixels, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct MapImage<T> {
    pub width: u32,
    pub height: u32,
    pub data: Vec<T>,
}

pub type HeightImage = MapImage<f32>;
pub type ControlImage = MapImage<u32>;
pub type ColorImage = MapImage<[u8; 4]>;

impl<T: Copy> MapImage<T> {
    pub fn filled(width: u32, height: u32, value: T) -> Self {
        MapImage { width, height, data: vec![value; (width * height) as usize] }
    }
    pub fn get(&self, x: u32, y: u32) -> T {
        self.data[(y * self.width + x) as usize]
    }
    pub fn set(&mut self, x: u32, y: u32, value: T) {
        let w = self.width;
        self.data[(y * w + x) as usize] = value;
    }
    pub fn size(&self) -> UVec2 {
        UVec2::new(self.width, self.height)
    }
}

impl HeightImage {
    /// The lowest and highest finite height (0, 0 when there are none).
    pub fn min_max(&self) -> Vec2 {
        let mut range = Vec2::new(f32::MAX, f32::MIN);
        for &h in self.data.iter().filter(|h| h.is_finite()) {
            range.x = range.x.min(h);
            range.y = range.y.max(h);
        }
        if range.x > range.y { Vec2::ZERO } else { range }
    }
}

/// The width and height of a square raw file holding `count` values (raw files carry no size).
fn square_side(count: usize) -> Result<u32, String> {
    let side = (count as f64).sqrt().round() as usize;
    if side * side != count {
        return Err(format!("a raw heightmap of {count} values isn't square: give its size"));
    }
    Ok(side as u32)
}

fn raw_size(count: usize, size: Option<UVec2>) -> Result<UVec2, String> {
    let size = match size {
        Some(s) if s.x > 0 && s.y > 0 => s,
        _ => UVec2::splat(square_side(count)?),
    };
    if (size.x as usize) * (size.y as usize) != count {
        return Err(format!("the file has {count} values, not {}×{}", size.x, size.y));
    }
    Ok(size)
}

/// Reads a heightmap file by its extension (`r16`, `raw`, `r32`, `png`). Normalised formats
/// (R16, PNG) are spread over `range` (low, high). Raw files are square unless `size` says.
pub fn read_heights(bytes: &[u8], extension: &str, range: Vec2, size: Option<UVec2>) -> Result<HeightImage, String> {
    let spread = |n: f32| n * (range.y - range.x) + range.x;
    match extension.to_ascii_lowercase().as_str() {
        "r16" | "raw" => {
            if !bytes.len().is_multiple_of(2) {
                return Err("an R16 file has an even number of bytes".into());
            }
            let size = raw_size(bytes.len() / 2, size)?;
            let data = bytes.as_chunks::<2>().0.iter().map(|b| spread(u16::from_le_bytes(*b) as f32 / 65535.0)).collect();
            Ok(MapImage { width: size.x, height: size.y, data })
        }
        "r32" => {
            if !bytes.len().is_multiple_of(4) {
                return Err("an R32 file's length is a multiple of 4 bytes".into());
            }
            let size = raw_size(bytes.len() / 4, size)?;
            let data = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            Ok(MapImage { width: size.x, height: size.y, data })
        }
        "png" => {
            let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            let luma = image.to_luma16();
            let data = luma.pixels().map(|p| spread(p.0[0] as f32 / 65535.0)).collect();
            Ok(MapImage { width: luma.width(), height: luma.height(), data })
        }
        "exr" => Err("EXR isn't supported: export R32 (raw 32-bit float) or 16-bit PNG/R16 instead".into()),
        other => Err(format!("heightmaps are r16, raw, r32 or png, not {other}")),
    }
}

/// Writes a heightmap by extension (`r16`, `raw`, `r32`, `png`). Normalised formats spread
/// `range` (by default the image's own lowest and highest height) over their values; the
/// range used is returned, as it's needed to read the file back.
pub fn write_heights(image: &HeightImage, extension: &str, range: Option<Vec2>) -> Result<(Vec<u8>, Vec2), String> {
    let range = range.filter(|r| r.y > r.x).unwrap_or_else(|| image.min_max());
    let scale = 65535.0 / if range.y - range.x != 0.0 { range.y - range.x } else { 1.0 };
    let normalised = |h: f32| -> u16 { if h.is_finite() { ((h - range.x) * scale).round().clamp(0.0, 65535.0) as u16 } else { 0 } };
    match extension.to_ascii_lowercase().as_str() {
        "r16" | "raw" => Ok((image.data.iter().flat_map(|&h| normalised(h).to_le_bytes()).collect(), range)),
        "r32" => Ok((image.data.iter().flat_map(|h| h.to_le_bytes()).collect(), range)),
        "png" => {
            let pixels: Vec<u16> = image.data.iter().map(|&h| normalised(h)).collect();
            let buffer = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(image.width, image.height, pixels).ok_or("the image's size doesn't match its pixels")?;
            let mut out = std::io::Cursor::new(Vec::new());
            buffer.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            Ok((out.into_inner(), range))
        }
        "exr" => Err("EXR isn't supported: export R32 (raw 32-bit float) or 16-bit PNG/R16 instead".into()),
        other => Err(format!("heightmaps are r16, raw, r32 or png, not {other}")),
    }
}

/// Reads a colour map PNG (any PNG; RGB without alpha gets alpha 0.5, no roughness change).
pub fn read_color_png(bytes: &[u8]) -> Result<ColorImage, String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let has_alpha = image.color().has_alpha();
    let rgba = image.to_rgba8();
    let data = rgba.pixels().map(|p| if has_alpha { p.0 } else { [p.0[0], p.0[1], p.0[2], COLOR_DEFAULT[3]] }).collect();
    Ok(MapImage { width: rgba.width(), height: rgba.height(), data })
}

pub fn write_color_png(image: &ColorImage) -> Result<Vec<u8>, String> {
    let pixels: Vec<u8> = image.data.iter().flatten().copied().collect();
    let buffer = image::RgbaImage::from_raw(image.width, image.height, pixels).ok_or("the image's size doesn't match its pixels")?;
    let mut out = std::io::Cursor::new(Vec::new());
    buffer.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Reads raw little-endian `u32` control pixels.
pub fn read_control_raw(bytes: &[u8], size: Option<UVec2>) -> Result<ControlImage, String> {
    if !bytes.len().is_multiple_of(4) {
        return Err("a control file's length is a multiple of 4 bytes".into());
    }
    let size = raw_size(bytes.len() / 4, size)?;
    Ok(MapImage { width: size.x, height: size.y, data: bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect() })
}

pub fn write_control_raw(image: &ControlImage) -> Vec<u8> {
    image.data.iter().flat_map(|c| c.to_le_bytes()).collect()
}

/// The maps to import: any of the three, all the same size.
#[derive(Default, Clone, Debug)]
pub struct ImportImages {
    pub height: Option<HeightImage>,
    pub control: Option<ControlImage>,
    pub color: Option<ColorImage>,
}

impl TerrainData {
    /// Imports images into the terrain with their top left corner at `position` (Terrain3D's
    /// `import_images`), adding the regions they cover. Heights are scaled, then offset; values
    /// that aren't normal numbers (NaN, infinities, 0) become the offset. Existing pixels outside
    /// the images stay.
    pub fn import_images(&mut self, images: &ImportImages, position: Vec3, offset: f32, scale: f32) -> Result<(), String> {
        let sizes: Vec<UVec2> = [images.height.as_ref().map(MapImage::size), images.control.as_ref().map(MapImage::size), images.color.as_ref().map(MapImage::size)].into_iter().flatten().collect();
        let Some(&size) = sizes.first() else { return Err("all images are empty: nothing to import".into()) };
        if sizes.iter().any(|s| *s != size) || size.x == 0 || size.y == 0 {
            return Err("the images have different sizes".into());
        }
        let region_size = self.region_size() as i32;
        let start = self.world_to_vgrid(position);
        let end = start + size.as_ivec2() - IVec2::ONE;
        let half = super::data::REGION_MAP_SIZE / 2;
        let (min_v, max_v) = (-half * region_size, half * region_size - 1);
        if start.x < min_v || start.y < min_v || end.x > max_v || end.y > max_v {
            let span = size.x.max(size.y);
            let mut needed = self.region_size();
            while needed < 2048 && span > needed * super::data::REGION_MAP_SIZE as u32 {
                needed <<= 1;
            }
            return Err(if needed > self.region_size() {
                format!("a {}×{} image doesn't fit in 32 regions of {}: use region_size {needed} or more, centred on the origin", size.x, size.y, region_size)
            } else {
                let centre = -size.as_vec2() * self.vertex_spacing() * 0.5;
                format!("the image doesn't fit there: try placing it at ({}, {}) to centre it", centre.x, centre.y)
            });
        }
        let heights: Option<Vec<f32>> = images.height.as_ref().map(|h| h.data.iter().map(|&v| if v.is_normal() { v * scale + offset } else { offset }).collect());
        let start_region = start.div_euclid(IVec2::splat(region_size));
        let end_region = end.div_euclid(IVec2::splat(region_size));
        for rz in start_region.y..=end_region.y {
            for rx in start_region.x..=end_region.x {
                let location = IVec2::new(rx, rz);
                let origin = location * region_size;
                let lo = origin.max(start);
                let hi = (origin + IVec2::splat(region_size - 1)).min(end);
                if hi.x < lo.x || hi.y < lo.y {
                    continue;
                }
                if !self.has_region(location) {
                    self.add_region(Region::blank(location, self.region_size()))?;
                }
                let region = self.region_mut(location).expect("just added");
                for z in lo.y..=hi.y {
                    for x in lo.x..=hi.x {
                        let src = ((z - start.y) as u32 * size.x + (x - start.x) as u32) as usize;
                        let pixel = UVec2::new((x - origin.x) as u32, (z - origin.y) as u32);
                        if let Some(h) = &heights {
                            region.set_height_at(pixel, h[src]);
                        }
                        if let Some(c) = &images.control {
                            region.set_control_at(pixel, super::control::Control(c.data[src]));
                        }
                        if let Some(c) = &images.color {
                            region.set_color_at(pixel, c.data[src]);
                        }
                    }
                }
                region.calc_height_range();
            }
        }
        self.calc_height_range(false);
        let range = self.height_range();
        if images.height.is_some() && range.y - range.x < 2.0 {
            bevy::log::warn!("No heights over 2 m: is this a normalised (0-1) heightmap? Scale it 300-500 times.");
        }
        Ok(())
    }

    /// The vertex grid rectangle the active regions cover: its corner and size in pixels.
    pub fn bounds(&self) -> Option<(IVec2, UVec2)> {
        let first = *self.region_locations().first()?;
        let (mut lo, mut hi) = (first, first);
        for &l in self.region_locations() {
            lo = lo.min(l);
            hi = hi.max(l);
        }
        let size = self.region_size() as i32;
        Some((lo * size, ((hi - lo + IVec2::ONE) * size).as_uvec2()))
    }

    /// One map over the smallest rectangle around every region, or over `rect` (vertex grid
    /// corner and size) where it meets them; empty space is the map's default (Terrain3D's
    /// `layered_to_image`). Returns the rectangle's vertex grid corner with it.
    fn layered<T: Copy>(&self, rect: Option<(IVec2, UVec2)>, empty: T, pick: impl Fn(&Region, UVec2) -> T) -> Option<(IVec2, MapImage<T>)> {
        let (data_lo, data_size) = self.bounds()?;
        let (lo, size) = match rect {
            Some((corner, size)) => {
                let lo = corner.max(data_lo);
                let hi = (corner + size.as_ivec2()).min(data_lo + data_size.as_ivec2());
                if hi.x <= lo.x || hi.y <= lo.y {
                    return None;
                }
                (lo, (hi - lo).as_uvec2())
            }
            None => (data_lo, data_size),
        };
        let mut image = MapImage::filled(size.x, size.y, empty);
        for y in 0..size.y {
            for x in 0..size.x {
                let vgrid = lo + IVec2::new(x as i32, y as i32);
                let location = vgrid.div_euclid(IVec2::splat(self.region_size() as i32));
                if let Some(region) = self.region(location) {
                    image.set(x, y, pick(region, self.vgrid_to_pixel(vgrid)));
                }
            }
        }
        Some((lo, image))
    }

    /// The height map over every region (empty space 0), and its vertex grid corner.
    pub fn export_heights(&self, rect: Option<(IVec2, UVec2)>) -> Option<(IVec2, HeightImage)> {
        self.layered(rect, 0.0, |r, p| r.height_at(p))
    }
    pub fn export_control(&self, rect: Option<(IVec2, UVec2)>) -> Option<(IVec2, ControlImage)> {
        self.layered(rect, CONTROL_DEFAULT.0, |r, p| r.control_at(p).0)
    }
    pub fn export_color(&self, rect: Option<(IVec2, UVec2)>) -> Option<(IVec2, ColorImage)> {
        self.layered(rect, COLOR_DEFAULT, |r, p| r.color_at(p))
    }

    /// Exports one map as a file's bytes, by extension: heights as `r16`/`raw`/`r32`/`png`
    /// (normalised over the terrain's height range), control as `u32`, colour as `png`.
    pub fn export_map(&self, map: MapType, extension: &str) -> Result<Vec<u8>, String> {
        match map {
            MapType::Height => {
                let (_, image) = self.export_heights(None).ok_or("the terrain has no regions")?;
                let range = self.height_range();
                Ok(write_heights(&image, extension, (range.y > range.x).then_some(range))?.0)
            }
            MapType::Control => Ok(write_control_raw(&self.export_control(None).ok_or("the terrain has no regions")?.1)),
            MapType::Color => write_color_png(&self.export_color(None).ok_or("the terrain has no regions")?.1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::settings::{TerrainSettings, WorldBackground};

    fn ramp(w: u32, h: u32) -> HeightImage {
        MapImage { width: w, height: h, data: (0..w * h).map(|i| (i % w) as f32 * 0.5 + (i / w) as f32).collect() }
    }

    #[test]
    fn heightmap_files_round_trip() {
        let image = ramp(16, 8);
        let range = image.min_max();
        assert_eq!(range, Vec2::new(0.0, 7.5 + 7.0));
        // R32 keeps exact heights.
        let (bytes, _) = write_heights(&image, "r32", None).unwrap();
        assert_eq!(read_heights(&bytes, "r32", Vec2::ZERO, Some(UVec2::new(16, 8))).unwrap(), image);
        assert!(read_heights(&bytes, "r32", Vec2::ZERO, None).is_err(), "not square without a size");
        // R16 and 16-bit PNG are normalised over the range, within 1/65535 of it.
        for ext in ["r16", "raw", "png"] {
            let (bytes, used) = write_heights(&image, ext, None).unwrap();
            assert_eq!(used, range);
            let back = read_heights(&bytes, ext, used, Some(UVec2::new(16, 8))).unwrap();
            assert_eq!(back.size(), image.size());
            for (a, b) in image.data.iter().zip(&back.data) {
                assert!((a - b).abs() <= (range.y - range.x) / 65535.0 + 1e-5, "{ext}: {a} vs {b}");
            }
        }
        assert!(read_heights(&[0; 8], "exr", Vec2::ZERO, None).unwrap_err().contains("EXR"));
    }

    #[test]
    fn importing_spans_and_creates_regions() {
        let mut s = TerrainSettings { region_size: 64, ..Default::default() };
        s.material.world_background = WorldBackground::None;
        let mut t = TerrainData::new(s);
        // 100×70 placed at (-30, -10) covers regions (-1..1, -1..0).
        let image = ramp(100, 70);
        t.import_images(&ImportImages { height: Some(image.clone()), ..Default::default() }, Vec3::new(-30.0, 0.0, -10.0), 5.0, 2.0).unwrap();
        assert_eq!(t.region_count(), 6);
        // Pixel (x, z) of the image is at world (-30 + x, -10 + z), scaled then offset; the
        // corner pixel is 0 (not a normal number), so it's the offset alone.
        assert_eq!(t.height(Vec3::new(-30.0, 0.0, -10.0)), 5.0);
        assert_eq!(t.height(Vec3::new(-30.0 + 37.0, 0.0, -10.0 + 12.0)), (37.0 * 0.5 + 12.0) * 2.0 + 5.0);
        assert_eq!(t.height(Vec3::new(69.0, 0.0, 59.0)), (99.0 * 0.5 + 69.0) * 2.0 + 5.0);
        // Outside the image, the new regions are flat.
        assert_eq!(t.height(Vec3::new(-60.0, 0.0, -60.0)), 0.0);
        // Exporting gives back the image, within the regions' rectangle.
        let (corner, all) = t.export_heights(None).unwrap();
        assert_eq!((corner, all.size()), (IVec2::new(-64, -64), UVec2::new(192, 128)));
        let (corner, part) = t.export_heights(Some((IVec2::new(-30, -10), UVec2::new(100, 70)))).unwrap();
        assert_eq!(corner, IVec2::new(-30, -10));
        let expected: Vec<f32> = image.data.iter().map(|&v| if v.is_normal() { v * 2.0 + 5.0 } else { 5.0 }).collect();
        assert_eq!(part.data, expected);
        // Too big for the region grid: says which region size would do.
        let huge = MapImage::filled(64 * 33, 4, 1.0f32);
        assert!(t.import_images(&ImportImages { height: Some(huge), ..Default::default() }, Vec3::new(-1024.0, 0.0, 0.0), 0.0, 1.0).unwrap_err().contains("region_size 128"));
    }

    #[test]
    fn colour_and_control_round_trip() {
        let colors = MapImage { width: 3, height: 2, data: vec![[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12], [13, 14, 15, 16], [17, 18, 19, 20], [21, 22, 23, 24]] };
        assert_eq!(read_color_png(&write_color_png(&colors).unwrap()).unwrap(), colors);
        let controls = MapImage { width: 2, height: 2, data: vec![1, 0xF800_0000, 42, u32::MAX] };
        assert_eq!(read_control_raw(&write_control_raw(&controls), None).unwrap(), controls);
    }
}
