//! The noise effect shaders sample (`fx.wesl`), baked on the CPU when a game starts: the same
//! fields as Ultra Elements' GPU bake (noise.js), so its spells' shaders see what they were made
//! with.
//!
//! - noise: N³ RGBA8, repeating. r: Perlin-Worley fbm (Perlin fbm dilated by Worley fbm,
//!   Schneider 2015); g/b/a: inverted Worley F1 fbm starting at 2/4/8 cells.
//! - curl: 64³ RGBA8, repeating. rgb: curl * 0.5 + 0.5 of a gradient-noise vector potential
//!   (Bridson et al. 2007), divergence-free.
//! - blackbody: 256 x 1, Planck against Wyman-Sloan-Shirley's CIE fit, linear sRGB, luminance 1,
//!   500 K to 20 000 K on a log scale.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};

const PW_LO: f32 = 0.53;
const PW_HI: f32 = 0.90;
const W_LO: f32 = 0.21;
const W_HI: f32 = 0.75;
const CURL_SCALE: f32 = 0.37;

fn pcg3d(mut v: [u32; 3]) -> [u32; 3] {
    for x in &mut v {
        *x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    }
    v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
    v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
    v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
    for x in &mut v {
        *x ^= *x >> 16;
    }
    v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
    v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
    v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
    v
}

fn hash_l(c: [i32; 3], p: i32, seed: u32) -> [u32; 3] {
    let wrap = |x: i32| {
        if x < 0 {
            x + p
        } else if x >= p {
            x - p
        } else {
            x
        }
    };
    let k = [0x9E37_79B9u32, 0x85EB_CA6B, 0xC2B2_AE35];
    pcg3d([0, 1, 2].map(|i| (wrap(c[i]) as u32).wrapping_add(seed.wrapping_mul(k[i]))))
}

fn hash3(c: [i32; 3], p: i32, seed: u32) -> Vec3 {
    let h = hash_l(c, p, seed);
    Vec3::new((h[0] >> 8) as f32, (h[1] >> 8) as f32, (h[2] >> 8) as f32) * (1.0 / 16_777_216.0)
}

/// Inverted Worley F1: 1 at feature points, about 0 on cell borders. `x` in cells.
fn worley(x: Vec3, p: i32, seed: u32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let i = [i.x as i32, i.y as i32, i.z as i32];
    let mut d = 8.0f32;
    for z in -1..=1 {
        for y in -1..=1 {
            for k in -1..=1 {
                let o = Vec3::new(k as f32, y as f32, z as f32);
                let r = o + hash3([i[0] + k, i[1] + y, i[2] + z], p, seed) - f;
                d = d.min(r.dot(r));
            }
        }
    }
    1.0 - d.sqrt().clamp(0.0, 1.0)
}

fn quintic(f: Vec3) -> Vec3 {
    f * f * f * (f * (f * 6.0 - 15.0) + 10.0)
}

/// Quintic gradient noise, about -1..1.
fn gnoise(x: Vec3, p: i32, seed: u32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = quintic(f);
    let i = [i.x as i32, i.y as i32, i.z as i32];
    let mut v = 0.0;
    for c in 0..8 {
        let o = [c & 1, (c >> 1) & 1, c >> 2];
        let of = Vec3::new(o[0] as f32, o[1] as f32, o[2] as f32);
        let s = (Vec3::ONE - of) * (Vec3::ONE - u) + of * u;
        let g = hash3([i[0] + o[0], i[1] + o[1], i[2] + o[2]], p, seed) * 2.0 - 1.0;
        v += s.x * s.y * s.z * g.dot(f - of);
    }
    v
}

/// The gradients of three independent gradient-noise fields at once (columns).
fn gnoise_grad3(x: Vec3, p: i32, seed: u32) -> [Vec3; 3] {
    let i = x.floor();
    let f = x - i;
    let u = quintic(f);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let i = [i.x as i32, i.y as i32, i.z as i32];
    let mut j = [Vec3::ZERO; 3];
    for c in 0..8 {
        let o = [c & 1, (c >> 1) & 1, c >> 2];
        let of = Vec3::new(o[0] as f32, o[1] as f32, o[2] as f32);
        let fo = f - of;
        let s = (Vec3::ONE - of) * (Vec3::ONE - u) + of * u;
        let ds = (Vec3::ONE - of) * -du + of * du;
        let w = s.x * s.y * s.z;
        let dw = Vec3::new(ds.x * s.y * s.z, s.x * ds.y * s.z, s.x * s.y * ds.z);
        let h = hash_l([i[0] + o[0], i[1] + o[1], i[2] + o[2]], p, seed);
        let g = |shift: u32| Vec3::new(((h[0] >> shift) & 1023) as f32, ((h[1] >> shift) & 1023) as f32, ((h[2] >> shift) & 1023) as f32) / 511.5 - 1.0;
        for (k, shift) in [22, 12, 2].into_iter().enumerate() {
            let gk = g(shift);
            j[k] += w * gk + gk.dot(fo) * dw;
        }
    }
    j
}

fn stretch(x: f32, lo: f32, hi: f32) -> f32 {
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

fn unorm(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn noise_texel(p: Vec3) -> [u8; 4] {
    let mut pf = 0.0;
    let mut amp = 1.0;
    for o in 0..5 {
        let cells = 4 << o;
        pf += gnoise(p * cells as f32, cells, 7) * amp;
        amp *= 0.5;
    }
    let perlin = (pf * 0.5 + 0.5).clamp(0.0, 1.0);
    let mut gba = Vec3::ZERO;
    for o in 0..5 {
        let k = Vec3::splat(o as f32) - Vec3::new(0.0, 1.0, 2.0);
        let step = |v: Vec3| Vec3::new(f32::from(v.x.abs() <= 0.5), f32::from(v.y.abs() <= 0.5), f32::from(v.z.abs() <= 0.5));
        let wt = 0.625 * step(k) + 0.25 * step(k - 1.0) + 0.125 * step(k - 2.0);
        let cells = 2 << o;
        gba += wt * worley(p * cells as f32, cells, o as u32 + 1);
    }
    let pw = gba.y + perlin * (1.0 - gba.y);
    [unorm(stretch(pw, PW_LO, PW_HI)), unorm(stretch(gba.x, W_LO, W_HI)), unorm(stretch(gba.y, W_LO, W_HI)), unorm(stretch(gba.z, W_LO, W_HI))]
}

fn curl_texel(p: Vec3) -> [u8; 4] {
    let mut j = [Vec3::ZERO; 3];
    let mut amp = 1.0;
    for o in 0..3 {
        let cells = 4 << o;
        let g = gnoise_grad3(p * cells as f32, cells, 11);
        for k in 0..3 {
            j[k] += g[k] * amp;
        }
        amp *= 0.6;
    }
    let curl = Vec3::new(j[2].y - j[1].z, j[0].z - j[2].x, j[1].x - j[0].y) * CURL_SCALE;
    [unorm(curl.x * 0.5 + 0.5), unorm(curl.y * 0.5 + 0.5), unorm(curl.z * 0.5 + 0.5), 255]
}

/// Bakes `size`³ texels of `texel`, slices on as many threads as there are cores.
fn bake(size: usize, texel: fn(Vec3) -> [u8; 4]) -> Vec<u8> {
    let mut data = vec![0u8; size * size * size * 4];
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 32);
    let slice = size * size * 4;
    let per = size.div_ceil(threads);
    std::thread::scope(|scope| {
        for (chunk, part) in data.chunks_mut(slice * per).enumerate() {
            scope.spawn(move || {
                for (zi, layer) in part.chunks_mut(slice).enumerate() {
                    let z = chunk * per + zi;
                    for y in 0..size {
                        for x in 0..size {
                            let p = Vec3::new((x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32, (z as f32 + 0.5) / size as f32);
                            let o = (y * size + x) * 4;
                            layer[o..o + 4].copy_from_slice(&texel(p));
                        }
                    }
                }
            });
        }
    });
    data
}

/// The noise texture's bytes (RGBA8, x fastest, then y, then z).
pub fn bake_noise(size: usize) -> Vec<u8> {
    bake(size, noise_texel)
}

/// The curl texture's bytes (RGBA8).
pub fn bake_curl(size: usize) -> Vec<u8> {
    bake(size, curl_texel)
}

/// The blackbody table: 256 linear colours with luminance 1, texel i at 500 K * 40^((i + 0.5) / 256).
pub fn blackbody_table() -> Vec<[f32; 3]> {
    let g = |x: f64, mu: f64, s1: f64, s2: f64| {
        let t = (x - mu) / if x < mu { s1 } else { s2 };
        (-0.5 * t * t).exp()
    };
    (0..256)
        .map(|i| {
            let kelvin = 500.0 * 40f64.powf((i as f64 + 0.5) / 256.0);
            let c2 = 1.438_776_9e7;
            let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
            for k in 0..95 {
                let l = 360.0 + k as f64 * 5.0;
                let b = 1.0 / (l.powi(5) * ((c2 / (l * kelvin)).exp() - 1.0));
                x += b * (1.056 * g(l, 599.8, 37.9, 31.0) + 0.362 * g(l, 442.0, 16.0, 26.7) - 0.065 * g(l, 501.1, 20.4, 26.2));
                y += b * (0.821 * g(l, 568.8, 46.9, 40.5) + 0.286 * g(l, 530.9, 16.3, 31.1));
                z += b * (1.217 * g(l, 437.0, 11.8, 36.0) + 0.681 * g(l, 459.0, 26.0, 13.8));
            }
            let (x, z) = (x / y, z / y);
            let r = (3.240_454_2 * x - 1.537_138_5 - 0.498_531_4 * z).max(0.0);
            let gg = (-0.969_266 * x + 1.876_010_8 + 0.041_556 * z).max(0.0);
            let b = (0.055_643_4 * x - 0.204_025_9 + 1.057_225_2 * z).max(0.0);
            let lum = 0.2126 * r + 0.7152 * gg + 0.0722 * b;
            [(r / lum) as f32, (gg / lum) as f32, (b / lum) as f32]
        })
        .collect()
}

/// A blackbody's colour at `kelvin`, as the shaders' `blackbody()` gives it.
pub fn blackbody(kelvin: f32) -> LinearRgba {
    use std::sync::OnceLock;
    static TABLE: OnceLock<Vec<[f32; 3]>> = OnceLock::new();
    let t = TABLE.get_or_init(blackbody_table);
    let u = ((kelvin / 500.0).ln() / 40f32.ln()).clamp(0.0, 1.0);
    let x = (u * 256.0 - 0.5).clamp(0.0, 255.0);
    let i = (x.floor() as usize).min(254);
    let f = x - i as f32;
    let (a, b) = (t[i], t[i + 1]);
    LinearRgba::rgb(a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f)
}

fn repeating(image: &mut Image) {
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        address_mode_w: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
}

/// A 3D RGBA8 texture that repeats, from baked bytes.
pub fn volume_image(size: u32, data: Vec<u8>) -> Image {
    let mut image = Image::new(Extent3d { width: size, height: size, depth_or_array_layers: size }, TextureDimension::D3, data, TextureFormat::Rgba8Unorm, RenderAssetUsages::RENDER_WORLD);
    repeating(&mut image);
    image
}

/// The blackbody table as a 256 x 1 texture.
pub fn blackbody_image() -> Image {
    let mut data = Vec::with_capacity(256 * 16);
    for c in blackbody_table() {
        for v in [c[0], c[1], c[2], 1.0] {
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut image = Image::new(Extent3d { width: 256, height: 1, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba32Float, RenderAssetUsages::RENDER_WORLD);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor { mag_filter: ImageFilterMode::Linear, min_filter: ImageFilterMode::Linear, ..default() });
    image
}

/// The bake running in the background.
#[derive(Resource)]
pub(super) struct Baking(Task<(Vec<u8>, Vec<u8>)>);

/// The noise texture's size (128, as the original's medium and higher quality).
pub const NOISE_SIZE: u32 = 128;
/// The curl texture's size.
pub const CURL_SIZE: u32 = 64;

pub(super) fn start(mut commands: Commands, textures: Res<super::FxTextures>, mut images: ResMut<Assets<Image>>) {
    if textures.noise.is_some() {
        return;
    }
    let mut set = textures.clone();
    set.blackbody = Some(images.add(blackbody_image()));
    commands.insert_resource(set);
    let task = AsyncComputeTaskPool::get().spawn(async { (bake_noise(NOISE_SIZE as usize), bake_curl(CURL_SIZE as usize)) });
    commands.insert_resource(Baking(task));
}

pub(super) fn finish(mut commands: Commands, baking: Option<ResMut<Baking>>, mut textures: ResMut<super::FxTextures>, mut images: ResMut<Assets<Image>>) {
    let Some(mut baking) = baking else { return };
    let Some((noise, curl)) = block_on(poll_once(&mut baking.0)) else { return };
    textures.noise = Some(images.add(volume_image(NOISE_SIZE, noise)));
    textures.curl = Some(images.add(volume_image(CURL_SIZE, curl)));
    commands.remove_resource::<Baking>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blackbody_runs_from_orange_to_white_to_blue() {
        let w = blackbody(6500.0);
        let max = w.red.max(w.green).max(w.blue);
        let min = w.red.min(w.green).min(w.blue);
        assert!(max / min < 1.15, "6500 K: {w:?}");
        let o = blackbody(1900.0);
        assert!(o.red > o.green && o.green > o.blue, "1900 K: {o:?}");
        for c in blackbody_table() {
            assert!((0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2] - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn the_noise_repeats_and_fills_its_range() {
        let n = bake_noise(16);
        let (lo, hi) = n.chunks(4).fold((255u8, 0u8), |(lo, hi), t| (lo.min(t[0]), hi.max(t[0])));
        assert!(lo < 40 && hi > 200, "noise r spans {lo}..{hi}");
        let c = bake_curl(8);
        assert!(c.chunks(4).any(|t| t[0] != 127 && t[0] != 128));
    }

    /// Writes the noise three.js games load (the elements pack's threejs/public/noise), and
    /// times the native bake: `Z3D_NOISE_OUT=<dir> cargo test --release -p z3d_engine
    /// --features vfx write_the_web_noise -- --ignored`.
    #[test]
    #[ignore]
    fn write_the_web_noise() {
        let start = std::time::Instant::now();
        let native = bake_noise(NOISE_SIZE as usize);
        eprintln!("{}^3 noise baked in {:?}", NOISE_SIZE, start.elapsed());
        assert_eq!(native.len(), (NOISE_SIZE as usize).pow(3) * 4);
        let Ok(dir) = std::env::var("Z3D_NOISE_OUT") else { return };
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{dir}/noise64.bin"), bake_noise(64)).unwrap();
        std::fs::write(format!("{dir}/curl64.bin"), bake_curl(64)).unwrap();
    }
}
