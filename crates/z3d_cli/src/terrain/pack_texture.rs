//! `z3d terrain pack-texture`: makes a terrain texture's two pictures from ordinary PBR maps (as
//! ambientCG, Poly Haven and most texture sites give them), packed as Terrain3D packs them:
//!
//! - `<out>_alb_ht.png`: the colour in RGB, the height in alpha;
//! - `<out>_nrm_rgh.png`: the normal (OpenGL, +Y up) in RGB, the roughness in alpha.
//!
//! A missing height is 0.5, a missing normal flat, a missing roughness 1 (fully rough).
//! DirectX normals (`--normal-dx`) have their green flipped; a gloss or smoothness map
//! (`--smoothness`) is inverted into roughness. Every map is resized to `--size` (default: the
//! colour map's), so a set's maps needn't match.

use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageBuffer, Rgba, RgbaImage};
use serde_json::json;

use crate::engine::Result;
use crate::run::emit;

/// What to pack.
#[derive(Debug, Clone, Default)]
pub struct PackInput {
    pub albedo: PathBuf,
    pub height: Option<PathBuf>,
    pub normal: Option<PathBuf>,
    pub roughness: Option<PathBuf>,
    pub normal_dx: bool,
    pub smoothness: bool,
    pub size: Option<u32>,
}

fn open(path: &Path, what: &str) -> Result<DynamicImage> {
    image::open(path).map_err(|e| format!("Couldn't read the {what} map {}: {e}", path.display()))
}

fn fit(image: DynamicImage, size: u32) -> DynamicImage {
    if image.width() == size && image.height() == size { image } else { image.resize_exact(size, size, FilterType::Lanczos3) }
}

/// A greyscale map as 8-bit values (16-bit maps keep their top byte, colour maps their red).
fn grey(image: DynamicImage) -> GrayImage {
    match image {
        DynamicImage::ImageLuma16(g) => ImageBuffer::from_fn(g.width(), g.height(), |x, y| image::Luma([(g.get_pixel(x, y)[0] >> 8) as u8])),
        DynamicImage::ImageLuma8(g) => g,
        other => {
            let rgb = other.to_rgb8();
            ImageBuffer::from_fn(rgb.width(), rgb.height(), |x, y| image::Luma([rgb.get_pixel(x, y)[0]]))
        }
    }
}

/// The two packed pictures.
pub fn pack_maps(input: &PackInput) -> Result<(RgbaImage, RgbaImage)> {
    let albedo = open(&input.albedo, "colour")?;
    let size = input.size.unwrap_or(albedo.width().max(albedo.height()));
    if size == 0 || size > 8192 {
        return Err(format!("--size is 1 to 8192 pixels, not {size}"));
    }
    let albedo = fit(albedo, size).to_rgb8();
    let height = input.height.as_deref().map(|p| open(p, "height")).transpose()?.map(|h| grey(fit(h, size)));
    let normal = input.normal.as_deref().map(|p| open(p, "normal")).transpose()?.map(|n| fit(n, size).to_rgb8());
    let rough = input.roughness.as_deref().map(|p| open(p, "roughness")).transpose()?.map(|r| grey(fit(r, size)));
    let alb_ht = ImageBuffer::from_fn(size, size, |x, y| {
        let c = albedo.get_pixel(x, y);
        let h = height.as_ref().map_or(128, |h| h.get_pixel(x, y)[0]);
        Rgba([c[0], c[1], c[2], h])
    });
    let nrm_rgh = ImageBuffer::from_fn(size, size, |x, y| {
        let [r, g, b] = normal.as_ref().map_or([128, 128, 255], |n| n.get_pixel(x, y).0);
        let g = if input.normal_dx { 255 - g } else { g };
        let rough = rough.as_ref().map_or(255, |m| m.get_pixel(x, y)[0]);
        let rough = if input.smoothness { 255 - rough } else { rough };
        Rgba([r, g, b, rough])
    });
    Ok((alb_ht, nrm_rgh))
}

/// `z3d terrain pack-texture --albedo ... --out textures/sand`.
pub fn pack_texture(input: &PackInput, out: &Path, json: bool) -> Result<u8> {
    let (alb_ht, nrm_rgh) = pack_maps(input)?;
    let name = out.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.is_empty()).ok_or("--out is a path and a name, such as assets/textures/sand")?;
    let folder = out.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&folder).map_err(|e| format!("Couldn't make {}: {e}", folder.display()))?;
    let alb_path = folder.join(format!("{name}_alb_ht.png"));
    let nrm_path = folder.join(format!("{name}_nrm_rgh.png"));
    alb_ht.save(&alb_path).map_err(|e| format!("Couldn't write {}: {e}", alb_path.display()))?;
    nrm_rgh.save(&nrm_path).map_err(|e| format!("Couldn't write {}: {e}", nrm_path.display()))?;
    let missing: Vec<&str> = [(input.height.is_none(), "height (0.5)"), (input.normal.is_none(), "normal (flat)"), (input.roughness.is_none(), "roughness (1)")]
        .into_iter()
        .filter_map(|(m, w)| m.then_some(w))
        .collect();
    let without = if missing.is_empty() { String::new() } else { format!("; without {}", missing.join(", ")) };
    let text = format!(
        "Wrote {} and {} ({}×{} px){without}.\nIn terrain.toml: [[textures]] albedo = \"…/{name}_alb_ht.png\", normal = \"…/{name}_nrm_rgh.png\" (paths relative to assets/ or public/).",
        alb_path.display(),
        nrm_path.display(),
        alb_ht.width(),
        alb_ht.height(),
    );
    if json {
        emit(json!({ "event": "terrain_pack_texture", "albedo": alb_path, "normal": nrm_path, "size": alb_ht.width(), "defaults": missing }));
    } else {
        println!("{text}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, image: DynamicImage) -> PathBuf {
        let path = dir.join(name);
        image.save(&path).unwrap();
        path
    }

    #[test]
    fn packs_terrain3d_style() {
        let dir = std::env::temp_dir().join(format!("z3d-pack-texture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let albedo = write(&dir, "c.png", DynamicImage::ImageRgb8(ImageBuffer::from_pixel(4, 4, image::Rgb([200, 100, 50]))));
        let height = write(&dir, "h.png", DynamicImage::ImageLuma16(ImageBuffer::from_pixel(4, 4, image::Luma([0x8000u16]))));
        let normal = write(&dir, "n.png", DynamicImage::ImageRgb8(ImageBuffer::from_pixel(4, 4, image::Rgb([120, 200, 250]))));
        let rough = write(&dir, "r.png", DynamicImage::ImageLuma8(ImageBuffer::from_pixel(2, 2, image::Luma([60]))));
        let input = PackInput { albedo: albedo.clone(), height: Some(height), normal: Some(normal), roughness: Some(rough), ..Default::default() };
        let (a, n) = pack_maps(&input).unwrap();
        assert_eq!(a.get_pixel(1, 1).0, [200, 100, 50, 128]);
        // The roughness map (2×2) is resized to the colour map's 4×4.
        assert_eq!(n.get_pixel(3, 3).0, [120, 200, 250, 60]);
        // DirectX normals flip green; smoothness inverts.
        let (_, dx) = pack_maps(&PackInput { normal_dx: true, smoothness: true, ..input.clone() }).unwrap();
        assert_eq!(dx.get_pixel(0, 0).0, [120, 55, 250, 195]);
        // Only the colour: height 0.5, flat normal, fully rough.
        let (a, n) = pack_maps(&PackInput { albedo, size: Some(8), ..Default::default() }).unwrap();
        assert_eq!((a.width(), a.get_pixel(0, 0)[3]), (8, 128));
        assert_eq!(n.get_pixel(0, 0).0, [128, 128, 255, 255]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
