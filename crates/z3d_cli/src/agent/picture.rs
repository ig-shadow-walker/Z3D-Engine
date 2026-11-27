//! Measurements of a picture `z3d shot` took, as evidence for how a game looks: how varied
//! its colours are, how much of it is one colour, how much detail (edges) it has, and how far
//! its light and dark parts are apart. They don't say a picture is good; low numbers point
//! at flat, empty or murky scenes, which an agent then looks at.
//!
//! Pictures are measured at 640 pixels wide (averaged down from larger ones), so the numbers
//! don't depend on the picture's size. As a guide, three reference pictures of a 3D game at
//! the scorecard's levels measured: basic 1.9 bits, 63% main colour, 4% edges, contrast 84;
//! premium 2.9 bits, 49%, 11%, 135; showcase 4.1 bits, 39%, 12%, 127.

use std::path::Path;

use serde::Serialize;

/// What a picture measures.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Measures {
    /// How varied the colours are: the entropy, in bits, of the colours rounded to 16 levels
    /// a channel (0: one colour; 12 at most). Flat scenes measure under about 2.5.
    pub colour_variety: f32,
    /// The share of the picture (0 to 1) in its most common colour (rounded as above). Over
    /// about 0.55: mostly one colour (empty sky, floor, fog, a blank screen).
    pub main_colour_share: f32,
    /// The share of the picture (0 to 1) on an edge: where brightness changes by more than 5%
    /// from one pixel to the next. Under about 0.06: few shapes, or shapes without detail.
    pub edge_share: f32,
    /// How far the bright parts are from the dark parts: the brightness of the brightest 5%
    /// less that of the darkest 5%, from 0 to 255. Under about 70: murky (fog, darkness,
    /// washed-out light).
    pub contrast: f32,
    /// The average brightness, from 0 (black) to 255 (white).
    pub brightness: f32,
    /// Every pixel is the same colour: nothing was drawn.
    pub blank: bool,
}

/// How bright a pixel looks, from 0 to 255.
fn luma(pixel: &[u8]) -> f32 {
    0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32
}

/// The width pictures are measured at.
const MEASURED_WIDTH: u32 = 640;

/// Measures a picture's RGBA pixels (`width × height × 4` bytes), as they are.
pub fn measure_pixels(width: u32, height: u32, rgba: &[u8]) -> Measures {
    let (width, height) = (width as usize, height as usize);
    let count = width * height;
    if count == 0 {
        return Measures { colour_variety: 0.0, main_colour_share: 1.0, edge_share: 0.0, contrast: 0.0, brightness: 0.0, blank: true };
    }
    let mut bins = vec![0u32; 4096];
    let mut levels = [0u32; 256];
    let mut lumas = vec![0f32; count];
    let mut total = 0.0f64;
    let first = &rgba[..4];
    let mut blank = true;
    for (i, pixel) in rgba.chunks_exact(4).take(count).enumerate() {
        let bin = (pixel[0] as usize >> 4) << 8 | (pixel[1] as usize >> 4) << 4 | (pixel[2] as usize >> 4);
        bins[bin] += 1;
        let l = luma(pixel);
        lumas[i] = l;
        levels[(l as usize).min(255)] += 1;
        total += l as f64;
        if blank && pixel[..3] != first[..3] {
            blank = false;
        }
    }

    let n = count as f32;
    let colour_variety = bins.iter().filter(|&&b| b > 0).map(|&b| {
        let p = b as f32 / n;
        -p * p.log2()
    }).sum::<f32>().abs();
    let main_colour_share = *bins.iter().max().unwrap() as f32 / n;

    // An edge: brightness changes by more than 5% of the range to the right or below.
    let mut edges = 0usize;
    for y in 0..height {
        for x in 0..width {
            let here = lumas[y * width + x];
            let right = if x + 1 < width { (lumas[y * width + x + 1] - here).abs() } else { 0.0 };
            let below = if y + 1 < height { (lumas[(y + 1) * width + x] - here).abs() } else { 0.0 };
            if right.max(below) > 12.75 {
                edges += 1;
            }
        }
    }

    // The brightness below which a share of the pixels are.
    let percentile = |share: f32| -> f32 {
        let target = (share * n) as u32;
        let mut seen = 0u32;
        for (level, &c) in levels.iter().enumerate() {
            seen += c;
            if seen > target {
                return level as f32;
            }
        }
        255.0
    };

    Measures {
        colour_variety: round(colour_variety, 2),
        main_colour_share: round(main_colour_share, 3),
        edge_share: round(edges as f32 / n, 3),
        contrast: round(percentile(0.95) - percentile(0.05), 1),
        brightness: round((total / count as f64) as f32, 1),
        blank,
    }
}

fn round(value: f32, places: i32) -> f32 {
    let scale = 10f32.powi(places);
    (value * scale).round() / scale
}

/// Measures a picture file (a PNG), averaged down to 640 pixels wide when it's wider.
pub fn measure(path: &Path) -> Result<Measures, String> {
    let mut image = image::open(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?.to_rgba8();
    if image.width() > MEASURED_WIDTH {
        let height = ((image.height() as f32 * MEASURED_WIDTH as f32 / image.width() as f32).round() as u32).max(1);
        image = image::imageops::thumbnail(&image, MEASURED_WIDTH, height);
    }
    Ok(measure_pixels(image.width(), image.height(), image.as_raw()))
}

/// The measures in a line, for people and agents reading the output.
pub fn describe(m: &Measures) -> String {
    if m.blank {
        return "blank: every pixel is the same colour".into();
    }
    format!(
        "colour variety {:.1} bits, main colour {:.0}%, edges {:.1}%, contrast {:.0}, brightness {:.0}",
        m.colour_variety,
        m.main_colour_share * 100.0,
        m.edge_share * 100.0,
        m.contrast,
        m.brightness
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, colour: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = colour(x, y);
                rgba.extend([r, g, b, 255]);
            }
        }
        rgba
    }

    #[test]
    fn flat_pictures_measure_low_and_busy_ones_high() {
        let flat = measure_pixels(64, 64, &picture(64, 64, |_, _| [40, 40, 50]));
        assert!(flat.blank && flat.colour_variety == 0.0 && flat.main_colour_share == 1.0 && flat.edge_share == 0.0 && flat.contrast == 0.0);

        let checks = measure_pixels(64, 64, &picture(64, 64, |x, y| if (x / 4 + y / 4) % 2 == 0 { [255, 255, 255] } else { [0, 0, 0] }));
        assert!(!checks.blank);
        assert!((checks.colour_variety - 1.0).abs() < 0.01, "two colours, half each: 1 bit ({checks:?})");
        assert!(checks.contrast > 250.0 && checks.edge_share > 0.2, "{checks:?}");

        let gradient = measure_pixels(256, 64, &picture(256, 64, |x, y| [x as u8, (y * 4) as u8, 255 - x as u8]));
        assert!(gradient.colour_variety > 4.0 && gradient.main_colour_share < 0.1 && gradient.edge_share < 0.01, "smooth: varied but no edges ({gradient:?})");
        assert!(describe(&gradient).contains("bits"));
    }
}
