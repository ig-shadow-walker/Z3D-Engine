//! Pictures of a terrain from above, for agents (and people) to see its layout without running
//! the game: heights (coloured by height and shaded by the sun), slopes, the control map and
//! the textures that show. North (-Z) is up, +X to the right; region edges are drawn as thin
//! dark lines and the world's origin as a small cross.

use super::files::{AutoShader, Grid, control_fields};

/// What a picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum MapKind {
    /// Heights: blue below 0, then green, brown and white up high, shaded from the north-west.
    Height,
    /// Slopes: green flat, yellow at 30°, red at 45° and up.
    Slope,
    /// The control map: each pixel's base and overlay texture mixed by their blend; autoshader
    /// pixels are pale, holes black, navigation tinted blue.
    Control,
    /// The texture that shows, as the material picks it (the autoshader resolved), shaded.
    Texture,
}

impl MapKind {
    pub fn name(self) -> &'static str {
        match self {
            MapKind::Height => "height",
            MapKind::Slope => "slope",
            MapKind::Control => "control",
            MapKind::Texture => "texture",
        }
    }
}

/// A texture's colour in pictures: z3d's built-in textures in their own colours, then a fixed
/// set of distinct colours by id.
pub fn texture_color(id: u32, built_in: bool) -> [u8; 3] {
    if built_in {
        match id {
            0 => return [128, 124, 118],
            1 => return [86, 140, 62],
            2 => return [142, 104, 66],
            3 => return [236, 238, 244],
            _ => {}
        }
    }
    const PALETTE: [[u8; 3]; 16] = [
        [128, 124, 118],
        [86, 140, 62],
        [142, 104, 66],
        [236, 238, 244],
        [214, 190, 120],
        [64, 96, 160],
        [170, 70, 60],
        [40, 90, 50],
        [150, 90, 170],
        [220, 140, 60],
        [90, 170, 170],
        [100, 60, 40],
        [190, 190, 80],
        [60, 60, 60],
        [230, 120, 160],
        [120, 160, 220],
    ];
    PALETTE[id as usize % 16]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn f(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

/// Colours by height, low to high (metres): water, shore, grass, forest, rock, snow.
fn height_color(h: f32, low: f32, high: f32) -> [f32; 3] {
    if h < 0.0 {
        let t = (-h / (-low).max(10.0)).clamp(0.0, 1.0);
        return mix([70.0, 130.0, 190.0], [20.0, 50.0, 110.0], t);
    }
    let stops: [(f32, [f32; 3]); 5] = [(0.0, [200.0, 190.0, 140.0]), (0.08, [96.0, 150.0, 70.0]), (0.4, [60.0, 105.0, 50.0]), (0.7, [130.0, 110.0, 90.0]), (0.95, [245.0, 245.0, 250.0])];
    let t = (h / high.max(low + 1.0).max(1.0)).clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        if t <= pair[1].0 {
            return mix(pair[0].1, pair[1].1, (t - pair[0].0) / (pair[1].0 - pair[0].0));
        }
    }
    stops[4].1
}

/// Light from the north-west and above, 0.35 (facing away) to 1.15 (facing it).
fn shade(normal: [f32; 3]) -> f32 {
    let light = [-0.5f32, 0.75, -0.43];
    let len = (light[0] * light[0] + light[1] * light[1] + light[2] * light[2]).sqrt();
    let d = (normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]) / len;
    0.35 + 0.8 * d.max(0.0)
}

/// Draws a picture of a grid, `max` pixels on its longer side at most (one per vertex when it
/// fits). Returns its width, height and RGB pixels.
pub fn draw(grid: &Grid, kind: MapKind, auto: AutoShader, built_in: bool, region_pixels: u32, max: u32) -> (u32, u32, Vec<u8>) {
    let longest = grid.width.max(grid.depth) as u32;
    let step = longest.div_ceil(max.max(16)).max(1) as usize;
    let (w, h) = (grid.width.div_ceil(step), grid.depth.div_ceil(step));
    let (low, high) = grid.height.iter().zip(&grid.present).filter(|(v, p)| **p && v.is_finite()).fold((f32::MAX, f32::MIN), |(lo, hi), (v, _)| (lo.min(*v), hi.max(*v)));
    let mut out = vec![0u8; w * h * 3];
    for py in 0..h {
        for px in 0..w {
            let (x, z) = ((px * step).min(grid.width - 1), (py * step).min(grid.depth - 1));
            let i = grid.index(x, z);
            let color: [f32; 3] = if !grid.present[i] {
                [24.0, 24.0, 28.0]
            } else {
                let (base, overlay, blend, hole, nav, is_auto) = control_fields(grid.control[i]);
                if hole {
                    [0.0, 0.0, 0.0]
                } else {
                    let normal = grid.normal(x, z);
                    let height = grid.height[i];
                    match kind {
                        MapKind::Height => {
                            let c = height_color(height, low, high);
                            let s = shade(normal);
                            [c[0] * s, c[1] * s, c[2] * s]
                        }
                        MapKind::Slope => {
                            let slope = grid.slope(x, z);
                            if slope < 30.0 {
                                mix([60.0, 160.0, 70.0], [230.0, 210.0, 60.0], slope / 30.0)
                            } else {
                                mix([230.0, 210.0, 60.0], [200.0, 40.0, 40.0], ((slope - 30.0) / 15.0).min(1.0))
                            }
                        }
                        MapKind::Control => {
                            let mut c = mix(f(texture_color(base, built_in)), f(texture_color(overlay, built_in)), blend);
                            if is_auto {
                                c = mix(c, [235.0, 235.0, 235.0], 0.6);
                            }
                            if nav {
                                c = mix(c, [40.0, 90.0, 255.0], 0.45);
                            }
                            c
                        }
                        MapKind::Texture => {
                            let (b, o, t) = if auto.on && is_auto { (auto.base, auto.overlay, auto.blend(normal[1], height)) } else { (base, overlay, blend) };
                            let c = mix(f(texture_color(b, built_in)), f(texture_color(o, built_in)), t);
                            let s = shade(normal);
                            [c[0] * s, c[1] * s, c[2] * s]
                        }
                    }
                }
            };
            let mut color = color;
            // Region edges and the origin.
            let (vx, vz) = (grid.start.0 + x as i32, grid.start.1 + z as i32);
            let on_edge = |v: i32| v.rem_euclid(region_pixels as i32) < step as i32;
            if on_edge(vx) || on_edge(vz) {
                color = mix(color, [0.0, 0.0, 0.0], 0.45);
            }
            let near_origin = vx.abs() <= (3 * step) as i32 && vz.abs() <= (3 * step) as i32;
            if near_origin && (vx.abs() < step as i32 || vz.abs() < step as i32) {
                color = [255.0, 40.0, 200.0];
            }
            let o = (py * w + px) * 3;
            for k in 0..3 {
                out[o + k] = color[k].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (w as u32, h as u32, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_show_what_they_say() {
        let mut g = Grid::new((-32, -32), (64, 64), 1.0);
        g.present.iter_mut().for_each(|p| *p = true);
        // A ramp up along +X, a hole in one corner.
        for z in 0..64 {
            for x in 0..64 {
                let i = g.index(x, z);
                g.height[i] = x as f32 * 2.0;
            }
        }
        let hole = g.index(60, 60);
        g.control[hole] |= 1 << 2;
        let auto = AutoShader { on: true, slope: 1.0, height_reduction: 0.1, base: 0, overlay: 1 };
        for kind in [MapKind::Height, MapKind::Slope, MapKind::Control, MapKind::Texture] {
            let (w, h, pixels) = draw(&g, kind, auto, true, 64, 1024);
            assert_eq!((w, h, pixels.len()), (64, 64, 64 * 64 * 3));
            let o = (60 * 64 + 60) * 3;
            assert_eq!(&pixels[o..o + 3], &[0, 0, 0], "{kind:?}: holes are black");
        }
        // Too big: drawn smaller.
        let (w, h, _) = draw(&g, MapKind::Height, auto, true, 64, 16);
        assert_eq!((w, h), (16, 16));
        // The slope picture of a 63° ramp is red.
        let (_, _, pixels) = draw(&g, MapKind::Slope, auto, true, 64, 1024);
        let o = (10 * 64 + 10) * 3;
        assert!(pixels[o] > 150 && pixels[o + 1] < 80, "{:?}", &pixels[o..o + 3]);
    }
}
