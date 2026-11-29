//! Brushes: the shape a terrain edit takes. A brush is a greyscale picture whose brightness is
//! how strongly the edit applies (1 full, 0 not at all), stretched over the brush's size in
//! metres. Terrain3D's editor brushes are pictures; z3d also has two drawn ones, `circle` and
//! `square`, so editing works without any files.
//!
//! Ported from Terrain3D (MIT, Copyright © 2023-2026 Cory Petkovsek, Roope Palmroos, and
//! Contributors; see LICENSE-Terrain3D.txt): the brush sampling in `Terrain3DEditor::_operate_map`
//! and `_get_rotated_uv`. Terrain3D's brush pictures are in the `terrain` pack
//! (`assets/packs/terrain/brushes/*.png`, 16-bit greyscale).

use bevy::math::Vec2;

/// The brushes z3d draws itself.
pub const BUILT_IN: [&str; 2] = ["circle", "square"];

/// A brush's shape.
#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    /// A disc: full strength in the middle, fading to nothing at the edge over the falloff.
    Circle,
    /// A square, fading the same way towards its sides.
    Square,
    /// A greyscale picture, row by row from the top (Terrain3D's brushes).
    Image { width: u32, height: u32, values: Vec<f32> },
}

impl Brush {
    /// A built-in brush by name (`circle`, `square`).
    pub fn built_in(name: &str) -> Option<Brush> {
        match name {
            "circle" => Some(Brush::Circle),
            "square" => Some(Brush::Square),
            _ => None,
        }
    }

    /// A brush from a PNG (greyscale or colour; colour brushes are read by their red channel,
    /// as Terrain3D reads its brushes).
    pub fn from_png(bytes: &[u8]) -> Result<Brush, String> {
        let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let (width, height) = (image.width(), image.height());
        if width == 0 || height == 0 {
            return Err("the brush picture is empty".into());
        }
        let values = if image.color().has_color() {
            image.to_rgba16().pixels().map(|p| p.0[0] as f32 / 65535.0).collect()
        } else {
            image.to_luma16().pixels().map(|p| p.0[0] as f32 / 65535.0).collect()
        };
        Ok(Brush::Image { width, height, values })
    }

    /// How strongly the brush applies at `uv` (0-1 across the brush, 0.5 its middle), turned
    /// by `rotation` radians. `falloff` (0-1) is how much of the radius fades out: 0 a hard
    /// edge, 1 a fade from the very middle. On a picture brush it adds a round fade on top of
    /// the picture (0: the picture as it is).
    pub fn alpha(&self, uv: Vec2, rotation: f32, falloff: f32) -> f32 {
        let uv = rotated_uv(uv, rotation);
        let centred = (uv - Vec2::splat(0.5)) * 2.0;
        let fade = |distance: f32| -> f32 {
            if distance >= 1.0 {
                return 0.0;
            }
            let start = 1.0 - falloff.clamp(0.0, 1.0);
            if distance <= start { 1.0 } else { 1.0 - super::data::smoothstep(start, 1.0, distance) }
        };
        match self {
            Brush::Circle => fade(centred.length()),
            Brush::Square => fade(centred.x.abs().max(centred.y.abs())),
            Brush::Image { width, height, values } => {
                // Nearest pixel, as Terrain3D samples (`Vector2i(uv * img_size)`).
                let x = ((uv.x * *width as f32) as u32).min(width - 1);
                let y = ((uv.y * *height as f32) as u32).min(height - 1);
                let value = values[(y * width + x) as usize];
                if falloff > 0.0 { value * fade(centred.length()) } else { value }
            }
        }
    }
}

/// `uv` turned about the brush's middle and kept inside it (Terrain3D's `_get_rotated_uv`).
pub fn rotated_uv(uv: Vec2, angle: f32) -> Vec2 {
    let offset = Vec2::splat(0.5);
    (Vec2::from_angle(angle).rotate(uv - offset) + offset).clamp(Vec2::ZERO, Vec2::ONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_brushes_fade_by_falloff() {
        let middle = Vec2::splat(0.5);
        // Hard edged: full strength to the edge, nothing past it.
        assert_eq!(Brush::Circle.alpha(middle, 0.0, 0.0), 1.0);
        assert_eq!(Brush::Circle.alpha(Vec2::new(0.95, 0.5), 0.0, 0.0), 1.0);
        assert_eq!(Brush::Circle.alpha(Vec2::new(0.9, 0.9), 0.0, 0.0), 0.0, "a disc's corners are outside it");
        assert_eq!(Brush::Square.alpha(Vec2::new(0.9, 0.9), 0.0, 0.0), 1.0, "a square's corners are inside it");
        // Full falloff: fades from the middle to nothing at the edge, smoothly and steadily.
        let mut last = 1.0;
        for i in 0..=10 {
            let a = Brush::Circle.alpha(Vec2::new(0.5 + i as f32 * 0.05, 0.5), 0.0, 1.0);
            assert!(a <= last + 1e-6, "{a} after {last}");
            last = a;
        }
        assert!(last.abs() < 1e-6);
        let half = Brush::Circle.alpha(Vec2::new(0.75, 0.5), 0.0, 1.0);
        assert!((half - 0.5).abs() < 0.01, "half way out is half strength: {half}");
        // Half falloff: the inner half is full strength.
        assert_eq!(Brush::Circle.alpha(Vec2::new(0.7, 0.5), 0.0, 0.5), 1.0);
        assert!(Brush::Circle.alpha(Vec2::new(0.9, 0.5), 0.0, 0.5) < 0.5);
        // The built-in names.
        assert_eq!(Brush::built_in("circle"), Some(Brush::Circle));
        assert_eq!(Brush::built_in("hill1"), None);
    }

    #[test]
    fn picture_brushes_sample_and_turn() {
        // 2×2: bright top left only.
        let brush = Brush::Image { width: 2, height: 2, values: vec![1.0, 0.0, 0.0, 0.0] };
        assert_eq!(brush.alpha(Vec2::new(0.25, 0.25), 0.0, 0.0), 1.0);
        assert_eq!(brush.alpha(Vec2::new(0.75, 0.25), 0.0, 0.0), 0.0);
        // Half a turn puts the bright corner at the bottom right.
        assert_eq!(brush.alpha(Vec2::new(0.75, 0.75), std::f32::consts::PI, 0.0), 1.0);
        assert_eq!(brush.alpha(Vec2::new(0.25, 0.25), std::f32::consts::PI, 0.0), 0.0);
        // A falloff adds a round fade: the picture's corner pixel is outside the circle.
        assert_eq!(brush.alpha(Vec2::new(0.02, 0.02), 0.0, 0.5), 0.0);
    }

    #[test]
    fn png_brushes_read_back() {
        // A 16-bit greyscale PNG as the converted Terrain3D brushes are written.
        let values: Vec<u16> = vec![0, 65535, 32768, 16384];
        let buffer = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(2, 2, values).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        buffer.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let Brush::Image { width, height, values } = Brush::from_png(&png.into_inner()).unwrap() else { panic!("a picture brush") };
        assert_eq!((width, height), (2, 2));
        assert_eq!(values[0], 0.0);
        assert_eq!(values[1], 1.0);
        assert!((values[2] - 0.5).abs() < 1e-4);
    }

    /// A Terrain3D brush as converted for the terrain pack (from EXR to 16-bit PNG): a soft
    /// disc, full in the middle and nothing in the corners.
    #[test]
    fn a_converted_terrain3d_brush_reads_back() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packs/terrain/z3d/assets/brushes/circle0.png");
        let brush = Brush::from_png(&std::fs::read(file).unwrap()).unwrap();
        let Brush::Image { width, height, .. } = &brush else { panic!("a picture brush") };
        assert_eq!((*width, *height), (256, 256));
        let middle = brush.alpha(Vec2::splat(0.5), 0.0, 0.0);
        assert!(middle > 0.95, "{middle}");
        assert!(brush.alpha(Vec2::splat(0.01), 0.0, 0.0) < 0.01);
        let half = brush.alpha(Vec2::new(0.75, 0.5), 0.0, 0.0);
        assert!(half > 0.1 && half < middle, "it fades out: {half}");
        // Round: the same strength the same distance out in any direction.
        let side = brush.alpha(Vec2::new(0.5, 0.75), 0.0, 0.0);
        assert!((half - side).abs() < 0.02, "{half} {side}");
    }
}
