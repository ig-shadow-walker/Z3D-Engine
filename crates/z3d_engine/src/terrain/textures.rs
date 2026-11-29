//! The ground textures as GPU texture arrays (Terrain3D's `Terrain3DAssets` texture arrays):
//! one array of albedo+height layers and one of normal+roughness layers, indexed by texture
//! id. From a terrain's `[[textures]]` PNGs, or, when it lists none, from z3d's procedural
//! set: rock (0), grass (1), dirt (2) and snow (3), so the autoshader's rock-on-slopes,
//! grass-on-the-flat looks like ground before a content pack brings real textures.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::image::{Image, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};

use super::settings::{TerrainSettings, TextureFiltering};

/// Edge length of the procedural textures.
pub const PROCEDURAL_SIZE: u32 = 512;

/// What a missing albedo file is: white, height 0.5.
const ALBEDO_MISSING: [u8; 4] = [255, 255, 255, 128];
/// What a missing normal file is: flat, roughness 1 (Terrain3D's `COLOR_NORMAL`).
const NORMAL_MISSING: [u8; 4] = [128, 128, 255, 255];

/// The sampler for ground textures: repeating, with Terrain3D's filtering choice.
pub fn ground_sampler(filtering: TextureFiltering) -> ImageSampler {
    let filter = if filtering.linear() { ImageFilterMode::Linear } else { ImageFilterMode::Nearest };
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        address_mode_w: ImageAddressMode::Repeat,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: ImageFilterMode::Linear,
        // wgpu allows anisotropy only with every filter linear.
        anisotropy_clamp: if filtering.anisotropic() && filtering.linear() { 16 } else { 1 },
        ..Default::default()
    })
}

/// Halves an RGBA8 layer (box filter), down to 1×1.
fn mip_chain(level0: &[u8], size: u32) -> Vec<u8> {
    let mut out = level0.to_vec();
    let mut prev = level0.to_vec();
    let mut s = size;
    while s > 1 {
        let n = (s / 2).max(1);
        let mut next = vec![0u8; (n * n * 4) as usize];
        for y in 0..n {
            for x in 0..n {
                for c in 0..4 {
                    let at = |px: u32, py: u32| prev[(((py.min(s - 1)) * s + px.min(s - 1)) * 4 + c) as usize] as u32;
                    let sum = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
                    next[((y * n + x) * 4 + c) as usize] = ((sum + 2) / 4) as u8;
                }
            }
        }
        out.extend_from_slice(&next);
        prev = next;
        s = n;
    }
    out
}

fn mip_count(size: u32) -> u32 {
    32 - size.max(1).leading_zeros()
}

/// RGBA8 layers of one size as a 2D array image with mipmaps.
pub fn array_image(layers: &[Vec<u8>], size: u32, srgb: bool, sampler: ImageSampler) -> Image {
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    let mut image = Image::new_uninit(Extent3d { width: size, height: size, depth_or_array_layers: layers.len().max(1) as u32 }, TextureDimension::D2, format, RenderAssetUsages::RENDER_WORLD);
    let mut data = Vec::new();
    for layer in layers {
        data.extend(mip_chain(layer, size));
    }
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = mip_count(size);
    image.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() });
    image.sampler = sampler;
    image
}

/// The texture arrays from `[[textures]]` and their PNG files' bytes (by asset path).
pub fn from_files(settings: &TerrainSettings, files: &HashMap<String, Vec<u8>>, filtering: TextureFiltering) -> Result<(Image, Image), String> {
    let decode = |path: &str| -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        if path.is_empty() {
            return Ok(None);
        }
        let bytes = files.get(path).ok_or_else(|| format!("[[textures]] {path} wasn't read"))?;
        let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| format!("[[textures]] {path}: {e}"))?;
        let rgba = image.to_rgba8();
        Ok(Some((rgba.width(), rgba.height(), rgba.into_raw())))
    };
    let build = |pick: fn(&super::settings::TextureSettings) -> &String, missing: [u8; 4], kind: &str| -> Result<(Vec<Vec<u8>>, u32), String> {
        let decoded: Vec<Option<(u32, u32, Vec<u8>)>> = settings.textures.iter().map(|t| decode(pick(t))).collect::<Result<_, _>>()?;
        let mut size = None;
        for (t, d) in settings.textures.iter().zip(&decoded) {
            if let Some((w, h, _)) = d {
                if w != h || !w.is_power_of_two() {
                    return Err(format!("[[textures]] {}: {kind} textures are square with a power of two side; this is {w}×{h}", pick(t)));
                }
                match size {
                    None => size = Some(*w),
                    Some(s) if s != *w => return Err(format!("[[textures]] {}: every {kind} texture must be the same size ({s}×{s}); this is {w}×{h}", pick(t))),
                    _ => {}
                }
            }
        }
        let size = size.unwrap_or(4);
        let layers = decoded.into_iter().map(|d| d.map_or_else(|| missing.repeat((size * size) as usize), |(_, _, px)| px)).collect();
        Ok((layers, size))
    };
    let (albedo, a_size) = build(|t| &t.albedo, ALBEDO_MISSING, "albedo")?;
    let (normal, n_size) = build(|t| &t.normal, NORMAL_MISSING, "normal")?;
    Ok((array_image(&albedo, a_size, true, ground_sampler(filtering)), array_image(&normal, n_size, false, ground_sampler(filtering))))
}

// ---- Procedural textures ----

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 16_777_215.0
}

/// Value noise that repeats every `period` cells, so the textures tile.
fn value_noise(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let w = |i: i32| i.rem_euclid(period);
    let a = hash(w(xi), w(yi), seed);
    let b = hash(w(xi + 1), w(yi), seed);
    let c = hash(w(xi), w(yi + 1), seed);
    let d = hash(w(xi + 1), w(yi + 1), seed);
    a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy
}

/// Tiling fractal noise over the unit square, 0-1.
fn fbm(u: f32, v: f32, freq: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut f) = (0.0, 0.5, 0.0, freq);
    for o in 0..octaves {
        sum += amp * value_noise(u * f as f32, v * f as f32, f, seed + o * 101);
        norm += amp;
        amp *= 0.5;
        f *= 2;
    }
    sum / norm
}

#[derive(Clone, Copy)]
struct Look {
    dark: [f32; 3],
    light: [f32; 3],
    roughness: f32,
    bump: f32,
    freq: i32,
    seed: u32,
}

/// One procedural texture set: albedo+height and normal(with baked AO)+roughness.
fn procedural_layer(look: Look, size: u32) -> (Vec<u8>, Vec<u8>) {
    let n = size as usize;
    let mut height = vec![0.0f32; n * n];
    let mut tint = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let mut h = fbm(u, v, look.freq, 6, look.seed);
            if look.seed == 1 {
                // Rock: ridges and strata.
                let r = 1.0 - (fbm(u, v, look.freq * 2, 4, 77) * 2.0 - 1.0).abs();
                h = h * 0.6 + r * r * 0.4;
            }
            height[y * n + x] = h;
            tint[y * n + x] = fbm(u, v, (look.freq / 2).max(1), 3, look.seed + 9);
        }
    }
    let mut albedo = Vec::with_capacity(n * n * 4);
    let mut normal = Vec::with_capacity(n * n * 4);
    let at = |x: i64, y: i64| height[(y.rem_euclid(n as i64) as usize) * n + x.rem_euclid(n as i64) as usize];
    for y in 0..n as i64 {
        for x in 0..n as i64 {
            let h = at(x, y);
            let t = tint[y as usize * n + x as usize];
            let shade = (0.55 + 0.9 * h).clamp(0.0, 1.4) * (0.85 + 0.3 * t);
            for c in 0..3 {
                let col = look.dark[c] + (look.light[c] - look.dark[c]) * t;
                albedo.push(((col * shade).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8);
            }
            albedo.push((h.clamp(0.0, 1.0) * 255.0).round() as u8);
            // OpenGL normal (+Y up the image), with AO baked into its length as Terrain3D's
            // packer does: n * (sqrt(ao) * 0.5 + 0.5).
            let dx = (at(x + 1, y) - at(x - 1, y)) * look.bump * n as f32 / 64.0;
            let dy = (at(x, y + 1) - at(x, y - 1)) * look.bump * n as f32 / 64.0;
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let ao = (0.35 + 0.9 * h).clamp(0.0, 1.0);
            let k = ao.sqrt() * 0.5 + 0.5;
            for c in [-dx / len, dy / len, 1.0 / len] {
                normal.push(((c * k * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            normal.push(((look.roughness + (t - 0.5) * 0.1).clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    (albedo, normal)
}

/// z3d's procedural ground: rock (0), grass (1), dirt (2), snow (3).
pub fn procedural(filtering: TextureFiltering) -> (Image, Image) {
    let looks = [
        Look { dark: [0.22, 0.21, 0.2], light: [0.42, 0.39, 0.35], roughness: 0.85, bump: 2.5, freq: 4, seed: 1 },
        Look { dark: [0.08, 0.17, 0.04], light: [0.24, 0.33, 0.1], roughness: 0.92, bump: 1.2, freq: 32, seed: 2 },
        Look { dark: [0.2, 0.14, 0.09], light: [0.36, 0.27, 0.18], roughness: 0.95, bump: 1.5, freq: 16, seed: 3 },
        Look { dark: [0.78, 0.8, 0.84], light: [0.93, 0.94, 0.96], roughness: 0.6, bump: 0.6, freq: 8, seed: 4 },
    ];
    let (albedo, normal): (Vec<_>, Vec<_>) = looks.iter().map(|l| procedural_layer(*l, PROCEDURAL_SIZE)).unzip();
    (array_image(&albedo, PROCEDURAL_SIZE, true, ground_sampler(filtering)), array_image(&normal, PROCEDURAL_SIZE, false, ground_sampler(filtering)))
}

/// The macro variation noise (Terrain3D's `noise_texture`): tiling greyscale fbm.
pub fn noise_texture() -> Image {
    let size = 256u32;
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let v = (fbm(x as f32 / size as f32, y as f32 / size as f32, 4, 5, 31) * 255.0) as u8;
            px.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let mut image = Image::new_uninit(Extent3d { width: size, height: size, depth_or_array_layers: 1 }, TextureDimension::D2, TextureFormat::Rgba8Unorm, RenderAssetUsages::RENDER_WORLD);
    image.data = Some(mip_chain(&px, size));
    image.texture_descriptor.mip_level_count = mip_count(size);
    image.sampler = ground_sampler(TextureFiltering::Linear);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mips_and_tiling() {
        assert_eq!(mip_count(512), 10);
        assert_eq!(mip_count(1), 1);
        let level0 = vec![255u8; 4 * 4 * 4];
        assert_eq!(mip_chain(&level0, 4).len(), (16 + 4 + 1) * 4);
        // The noise repeats over the unit square.
        assert!((fbm(0.0, 0.3, 4, 5, 7) - fbm(1.0, 0.3, 4, 5, 7)).abs() < 1e-5);
        let image = array_image(&[vec![0; 64], vec![0; 64]], 4, true, ImageSampler::Default);
        assert_eq!(image.texture_descriptor.size.depth_or_array_layers, 2);
        assert_eq!(image.data.unwrap().len(), 2 * (16 + 4 + 1) * 4);
    }

    #[test]
    fn texture_sizes_must_match() {
        let png = |side: u32| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(side, side).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let mut settings = TerrainSettings::default();
        for (name, file) in [("a", "a.png"), ("b", "b.png")] {
            settings.textures.push(super::super::settings::TextureSettings { name: name.into(), albedo: file.into(), ..Default::default() });
        }
        let mut files = HashMap::from([("a.png".to_string(), png(8)), ("b.png".to_string(), png(8))]);
        let (albedo, normal) = from_files(&settings, &files, TextureFiltering::Linear).unwrap();
        assert_eq!(albedo.texture_descriptor.size, Extent3d { width: 8, height: 8, depth_or_array_layers: 2 });
        assert_eq!(normal.texture_descriptor.size.width, 4, "no normal files: flat filler");
        files.insert("b.png".into(), png(16));
        assert!(from_files(&settings, &files, TextureFiltering::Linear).unwrap_err().contains("same size"));
    }
}
