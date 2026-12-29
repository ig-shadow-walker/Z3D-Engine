//! Pictures of an animation: the character on some frames, from some sides, on one sheet with a
//! grid in metres. Drawn here on the CPU, so it works anywhere, with no window and no graphics card.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{DMat4, DVec3, Mat4, Vec3};
use image::{Rgb, RgbImage, RgbaImage};
use serde_json::{Value, json};

use super::clip::Clip;
use super::names::Side;
use super::points;
use super::pose::Pose;
use super::props;
use super::rig::Rig;
use super::scene::{Material, Scene, Surface};
use super::stances::Stance;
use super::work::Work;

/// A side to look from: degrees round to the character's left, or from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Round(f64),
    Top,
}

pub const VIEWS: [&str; 6] = ["front", "left", "back", "right", "corner", "top"];

impl View {
    pub fn parse(s: &str) -> Result<View, String> {
        Ok(match s {
            "front" => View::Round(0.0),
            "left" => View::Round(90.0),
            "back" => View::Round(180.0),
            "right" => View::Round(-90.0),
            "corner" => View::Round(40.0),
            "top" => View::Top,
            _ => View::Round(s.parse().map_err(|_| format!("{s} isn't a side: use {} or degrees round to the character's left", VIEWS.join(", ")))?),
        })
    }

    fn name(self) -> String {
        VIEWS.iter().find(|v| View::parse(v) == Ok(self)).map_or_else(|| if let View::Round(a) = self { format!("{a} deg") } else { String::new() }, |v| v.to_string())
    }

    /// Picture-right, picture-up and towards the viewer.
    fn axes(self, rig: &Rig) -> [DVec3; 3] {
        match self {
            View::Round(a) => {
                let (right, near) = points::view_axes(rig, a);
                [right, DVec3::Y, near]
            }
            // Its front towards the bottom of the picture, its left on the right as from the front.
            View::Top => [rig.left, -rig.forward, DVec3::Y],
        }
    }
}

pub struct Look {
    pub frames: Vec<i32>,
    pub views: Vec<View>,
    /// Pixels across one picture of the sheet.
    pub width: u32,
    pub height: u32,
    /// Draw the bones over the character, its left blue and its right red.
    pub bones: bool,
    /// Draw the way of a bone or prop through the whole clip.
    pub trail: Option<String>,
    /// Look only at this part: a bone, with this many metres round it.
    pub near: Option<(String, f64)>,
    /// Keep the character in the middle. None: when it travels far.
    pub follow: Option<bool>,
    /// Look only at these points of the skin, with this many metres round them.
    pub about: Option<(Vec<u32>, f64)>,
    /// A colour for every point of the skin instead of the materials (linear).
    pub colors: Option<Vec<[f32; 3]>>,
    /// These poses instead of the clip's frames.
    pub stances: Vec<Stance>,
}

/// What isn't held by the bone being shown.
const NOT_HELD: [f32; 3] = [0.36, 0.37, 0.40];

/// How much a bone holds, as every rigging tool colours it: blue a little, green half, red all of it.
pub fn weight_color(share: f32) -> [f32; 3] {
    const RAMP: [[f32; 3]; 5] = [[0.10, 0.25, 0.95], [0.05, 0.75, 0.90], [0.20, 0.80, 0.25], [0.98, 0.82, 0.10], [0.90, 0.10, 0.08]];
    let at = share.clamp(0.0, 1.0) * 4.0;
    let k = (at as usize).min(3);
    let held = (share / 0.01).clamp(0.0, 1.0);
    std::array::from_fn(|c| {
        let color = (RAMP[k][c] + (RAMP[k + 1][c] - RAMP[k][c]) * (at - k as f32)).powf(2.2);
        NOT_HELD[c].powf(2.2) * (1.0 - held) + color * held
    })
}

/// A colour of its own for every bone, far apart for neighbours. The window has the same.
pub fn bone_color(order: usize) -> [f32; 3] {
    let hue = (order as f32 * 0.618_034).fract() * 6.0;
    let light = [0.56, 0.7, 0.44][order % 3];
    let strong = 0.72 * (1.0 - (2.0 * light - 1.0f32).abs());
    let x = strong * (1.0 - (hue % 2.0 - 1.0).abs());
    let rgb = [[strong, x, 0.0], [x, strong, 0.0], [0.0, strong, x], [0.0, x, strong], [x, 0.0, strong], [strong, 0.0, x]][(hue as usize).min(5)];
    rgb.map(|c| (c + light - strong / 2.0).powf(2.2))
}

/// One surface ready to draw.
struct Part {
    node: usize,
    skin: Option<usize>,
    surface: Surface,
    morphs: Vec<usize>,
}

struct Painter<'a> {
    scene: &'a Scene,
    parts: Vec<Part>,
    materials: Vec<Material>,
}

impl<'a> Painter<'a> {
    fn new(rig: &Rig, scene: &'a Scene) -> Painter<'a> {
        let mut parts = Vec::new();
        for (node, n) in scene.nodes.iter().enumerate() {
            let Some(mesh) = n.mesh else { continue };
            let count = rig.shapes.iter().flat_map(|s| &s.places).filter(|p| p.0 == node).count();
            let morphs: Vec<usize> = (0..count).filter_map(|k| rig.shapes.iter().position(|s| s.places.contains(&(node, k)))).collect();
            parts.extend(scene.surfaces(mesh).into_iter().map(|surface| Part { node, skin: n.skin, surface, morphs: morphs.clone() }));
        }
        Painter { scene, parts, materials: scene.materials() }
    }

    /// A surface's corners in the scene. `step` skips some, for measuring.
    fn corners(&self, part: &Part, pose: &Pose, step: usize) -> Vec<Vec3> {
        let s = &part.surface;
        let own = pose.world[part.node].as_mat4();
        let bones: Option<Vec<Mat4>> = part.skin.and_then(|k| self.scene.skins.get(k)).filter(|_| !s.joints.is_empty() && !s.weights.is_empty()).map(|k| k.joints.iter().zip(&k.inverse).map(|(j, i)| (pose.world[*j] * *i).as_mat4()).collect());
        let morphs: Vec<(&Vec<[f32; 3]>, f32)> = part.morphs.iter().zip(&s.morphs).map(|(k, m)| (m, pose.shapes[*k] as f32)).filter(|(m, w)| *w != 0.0 && !m.is_empty()).collect();
        (0..s.positions.len())
            .step_by(step)
            .map(|k| {
                let mut p = Vec3::from(s.positions[k]);
                for (m, w) in &morphs {
                    p += Vec3::from(m[k]) * *w;
                }
                match &bones {
                    Some(b) => {
                        let (mut out, mut all) = (Vec3::ZERO, 0.0);
                        for c in 0..4 {
                            let w = s.weights[k][c];
                            if w > 0.0
                                && let Some(m) = b.get(s.joints[k][c] as usize)
                            {
                                out += m.transform_point3(p) * w;
                                all += w;
                            }
                        }
                        if all > 0.0 { out / all } else { own.transform_point3(p) }
                    }
                    None => own.transform_point3(p),
                }
            })
            .collect()
    }
}

/// How the scene lies on a picture.
#[derive(Clone, Copy)]
struct Camera {
    right: DVec3,
    up: DVec3,
    near: DVec3,
    /// What's in the middle of the picture, along right and up.
    middle: [f64; 2],
    /// Pixels a scene unit.
    scale: f64,
    size: [f64; 2],
}

impl Camera {
    fn on(&self, p: DVec3) -> [f64; 3] {
        [self.size[0] / 2.0 + (p.dot(self.right) - self.middle[0]) * self.scale, self.size[1] / 2.0 - (p.dot(self.up) - self.middle[1]) * self.scale, p.dot(self.near) * self.scale]
    }
}

/// How many times finer than the picture it's drawn, for smooth edges.
const FINE: usize = 2;
const PAPER: [f32; 3] = [0.80, 0.83, 0.87];

struct Canvas {
    w: usize,
    h: usize,
    color: Vec<[f32; 3]>,
    depth: Vec<f32>,
}

fn linear(c: u8) -> f32 {
    (c as f32 / 255.0).powf(2.2)
}

impl Canvas {
    fn surface(&mut self, cam: &Camera, corners: &[Vec3], s: &Surface, material: Option<&Material>, colors: Option<&[[f32; 3]]>) {
        let fine = FINE as f32;
        let (right, up, near) = (cam.right.as_vec3(), cam.up.as_vec3(), cam.near.as_vec3());
        let (scale, mid) = (cam.scale as f32, cam.middle.map(|v| v as f32));
        let half = [cam.size[0] as f32 / 2.0, cam.size[1] as f32 / 2.0];
        let at: Vec<Vec3> = corners.iter().map(|p| Vec3::new((half[0] + (p.dot(right) - mid[0]) * scale) * fine, (half[1] - (p.dot(up) - mid[1]) * scale) * fine, p.dot(near) * scale)).collect();
        let mut normals = vec![Vec3::ZERO; corners.len()];
        for t in s.indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| corners[i as usize]);
            let n = (b - a).cross(c - a);
            for i in t {
                normals[*i as usize] += n;
            }
        }
        let light = (near * 0.75 + up * 0.7 - right * 0.45).normalize();
        let plain = material.map_or([0.75, 0.75, 0.78], |m| [m.color[0], m.color[1], m.color[2]]);
        let picture: Option<&RgbaImage> = material.and_then(|m| m.picture.as_ref()).filter(|_| !s.uvs.is_empty() && colors.is_none());
        let cutout = material.is_some_and(|m| m.cutout);
        for t in s.indices.chunks_exact(3) {
            let i = [t[0] as usize, t[1] as usize, t[2] as usize];
            let [a, b, c] = i.map(|k| at[k]);
            let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            if !area.is_finite() || area.abs() < 1e-9 {
                continue;
            }
            let (x0, x1) = (a.x.min(b.x).min(c.x).max(0.0), a.x.max(b.x).max(c.x).min(self.w as f32 - 1.0));
            let (y0, y1) = (a.y.min(b.y).min(c.y).max(0.0), a.y.max(b.y).max(c.y).min(self.h as f32 - 1.0));
            if x0 > x1 || y0 > y1 {
                continue;
            }
            for y in y0.floor() as usize..=y1 as usize {
                for x in x0.floor() as usize..=x1 as usize {
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    let wb = ((p[0] - a.x) * (c.y - a.y) - (p[1] - a.y) * (c.x - a.x)) / area;
                    let wc = ((b.x - a.x) * (p[1] - a.y) - (b.y - a.y) * (p[0] - a.x)) / area;
                    let wa = 1.0 - wb - wc;
                    if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                        continue;
                    }
                    let z = a.z * wa + b.z * wb + c.z * wc;
                    let o = y * self.w + x;
                    if z <= self.depth[o] {
                        continue;
                    }
                    let mut base = colors.map_or(plain, |l| std::array::from_fn(|k| l[i[0]][k] * wa + l[i[1]][k] * wb + l[i[2]][k] * wc));
                    if let Some(img) = picture {
                        let uv = [0, 1].map(|k| s.uvs[i[0]][k] * wa + s.uvs[i[1]][k] * wb + s.uvs[i[2]][k] * wc);
                        let px = img.get_pixel(((uv[0].rem_euclid(1.0) * img.width() as f32) as u32).min(img.width() - 1), ((uv[1].rem_euclid(1.0) * img.height() as f32) as u32).min(img.height() - 1));
                        if cutout && px[3] < 128 {
                            continue;
                        }
                        base = [0, 1, 2].map(|k| base[k] * linear(px[k]));
                    }
                    let mut n = (normals[i[0]] * wa + normals[i[1]] * wb + normals[i[2]] * wc).normalize_or(near);
                    if n.dot(near) < 0.0 {
                        n = -n;
                    }
                    // Very dark clothes still have to show their shape.
                    let shade = 0.30 + 0.25 * n.dot(up).max(0.0) + 0.75 * n.dot(light).max(0.0);
                    self.depth[o] = z;
                    self.color[o] = base.map(|c| (c * 0.94 + 0.025) * shade);
                }
            }
        }
    }

    fn finish(&self) -> RgbImage {
        RgbImage::from_fn((self.w / FINE) as u32, (self.h / FINE) as u32, |x, y| {
            let mut sum = [0.0; 3];
            for dy in 0..FINE {
                for dx in 0..FINE {
                    let c = self.color[(y as usize * FINE + dy) * self.w + x as usize * FINE + dx];
                    (0..3).for_each(|k| sum[k] += c[k]);
                }
            }
            Rgb(sum.map(|c| ((c / (FINE * FINE) as f32).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8))
        })
    }
}

// ---------- lines and words ----------

pub fn dot(img: &mut RgbImage, at: [f64; 2], radius: f64, color: [u8; 3]) {
    for y in (at[1] - radius).floor() as i64..=(at[1] + radius).ceil() as i64 {
        for x in (at[0] - radius).floor() as i64..=(at[0] + radius).ceil() as i64 {
            let far = (x as f64 + 0.5 - at[0]).hypot(y as f64 + 0.5 - at[1]);
            blend(img, x, y, color, (radius + 0.5 - far).clamp(0.0, 1.0));
        }
    }
}

fn blend(img: &mut RgbImage, x: i64, y: i64, color: [u8; 3], a: f64) {
    if a > 0.0 && x >= 0 && y >= 0 && x < img.width() as i64 && y < img.height() as i64 {
        let p = img.get_pixel_mut(x as u32, y as u32);
        (0..3).for_each(|k| p[k] = (p[k] as f64 * (1.0 - a) + color[k] as f64 * a).round() as u8);
    }
}

pub fn line(img: &mut RgbImage, a: [f64; 2], b: [f64; 2], wide: f64, color: [u8; 3]) {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let (x0, x1) = ((a[0].min(b[0]) - wide).max(0.0), (a[0].max(b[0]) + wide).min(w - 1.0));
    let (y0, y1) = ((a[1].min(b[1]) - wide).max(0.0), (a[1].max(b[1]) + wide).min(h - 1.0));
    if x0 > x1 || y0 > y1 {
        return;
    }
    let d = [b[0] - a[0], b[1] - a[1]];
    let long = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
    for y in y0 as i64..=y1 as i64 {
        for x in x0 as i64..=x1 as i64 {
            let p = [x as f64 + 0.5 - a[0], y as f64 + 0.5 - a[1]];
            let t = ((p[0] * d[0] + p[1] * d[1]) / long).clamp(0.0, 1.0);
            blend(img, x, y, color, (wide / 2.0 + 0.5 - (p[0] - d[0] * t).hypot(p[1] - d[1] * t)).clamp(0.0, 1.0));
        }
    }
}

/// Letters of five by seven dots: a row a number, the leftmost dot the highest bit.
fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [28, 18, 17, 17, 17, 18, 28],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 17, 25, 21, 19, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 17, 10, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        ',' => [0, 0, 0, 0, 12, 4, 8],
        ':' => [0, 12, 12, 0, 12, 12, 0],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        '/' => [1, 1, 2, 4, 8, 16, 16],
        ' ' => [0; 7],
        _ => [0, 0, 14, 14, 14, 0, 0],
    }
}

/// Writes words, `big` pixels a dot. Gives how wide they are.
pub fn words(img: &mut RgbImage, at: [i64; 2], big: i64, text: &str, color: [u8; 3]) -> i64 {
    let mut x = at[0];
    for c in text.chars() {
        for (row, bits) in glyph(c).into_iter().enumerate() {
            for col in 0..5 {
                if bits >> (4 - col) & 1 == 1 {
                    for d in 0..big * big {
                        blend(img, x + col * big + d % big, at[1] + row as i64 * big + d / big, color, 1.0);
                    }
                }
            }
        }
        x += 6 * big;
    }
    x - at[0]
}

const INK: [u8; 3] = [32, 36, 44];
const LEFT: [u8; 3] = [32, 104, 255];
const RIGHT: [u8; 3] = [232, 48, 48];
const CENTER: [u8; 3] = [245, 180, 30];

fn side_color(side: Side) -> [u8; 3] {
    match side {
        Side::Left => LEFT,
        Side::Right => RIGHT,
        Side::Center => CENTER,
    }
}

/// Lines between the body's joints, for a model with no mesh to draw and for `bones`.
fn draw_bones(img: &mut RgbImage, rig: &Rig, pose: &Pose, on: &dyn Fn(DVec3) -> [f64; 2]) {
    let main = !rig.human.is_empty();
    let shown: Vec<bool> = {
        let mut s = vec![!main; rig.nodes.len()];
        rig.human.values().for_each(|i| s[*i] = true);
        s
    };
    let side = |i: usize| rig.human.iter().find(|(_, k)| **k == i).map_or(Side::Center, |(s, _)| s.0);
    for i in rig.bones().filter(|i| shown[*i]) {
        let mut up = rig.nodes[i].up;
        while up.is_some_and(|u| !shown[u]) {
            up = rig.nodes[up.unwrap()].up;
        }
        if let Some(u) = up {
            line(img, on(pose.at(u)), on(pose.at(i)), 2.0, side_color(side(i)));
        }
    }
    for i in rig.bones().filter(|i| shown[*i]) {
        dot(img, on(pose.at(i)), 2.5, side_color(side(i)));
    }
}

/// Which frames say most about a clip: up to `count`, spread evenly, first and last included.
pub fn spread_frames(length: i32, looping: bool, count: i32) -> Vec<i32> {
    let count = count.clamp(1, length + 1);
    if count == 1 {
        return vec![0];
    }
    // The last frame of a loop looks like the first.
    let end = if looping && length >= count { length as f64 * (count - 1) as f64 / count as f64 } else { length as f64 };
    let mut out: Vec<i32> = (0..count).map(|k| (end * k as f64 / (count - 1) as f64).round() as i32).collect();
    out.dedup();
    out
}

/// Draws the sheet, and says what's on it.
pub fn sheet(work: &Work, clip: &Clip, o: &Look) -> Result<(RgbImage, Value), String> {
    let rig = &work.rig;
    let body = Painter::new(rig, &work.scene);
    // A prop's own nodes stay as they are; only the whole of it moves.
    let props: Vec<_> = work.doc.props.iter().filter_map(|p| work.things.get(&p.name).map(|t| (p, t, Rig::build(&t.scene)))).filter_map(|(p, t, r)| Some((p, t, r.ok()?))).collect();
    let prop_parts: Vec<_> = props.iter().map(|(p, t, r)| (*p, *t, Pose::rest(r), Painter::new(r, &t.scene))).collect();
    let poses: Vec<(i32, Pose)> = if o.stances.is_empty() { o.frames.iter().map(|f| (*f, work.pose(clip, *f as f64))).collect() } else { o.stances.iter().map(|s| (0, s.pose.clone())).collect() };
    let titles: Vec<String> = if o.stances.is_empty() { o.frames.iter().map(i32::to_string).collect() } else { o.stances.iter().map(|s| s.name.clone()).collect() };
    // The skin's own colours for a part; what has no skin stays plain while weights are shown.
    let colors = |part: &Part| {
        let (list, skin) = (o.colors.as_ref()?, work.skin.as_ref()?);
        let own = skin.parts.iter().find(|p| Some(p.mesh) == work.scene.nodes[part.node].mesh && p.primitive == part.surface.primitive)?;
        Some(&list[own.start..own.start + own.count])
    };
    let drawable = !body.parts.is_empty();
    let trail = o.trail.as_deref().map(|t| work.path(clip, t)).transpose()?;

    // ---- how it all fits ----
    let total: usize = body.parts.iter().map(|p| p.surface.positions.len()).sum();
    let step = total / 6000 + 1;
    let spots: Vec<Vec<DVec3>> = poses
        .iter()
        .map(|(f, pose)| {
            let mut out: Vec<DVec3> = body.parts.iter().flat_map(|p| body.corners(p, pose, step)).map(|v| v.as_dvec3()).filter(|v| v.is_finite()).collect();
            if !drawable {
                out.extend(rig.bones().map(|i| pose.at(i)));
            }
            for (p, t, _, _) in &prop_parts {
                if let Some(m) = props::place(rig, pose, p, clip, *f as f64) {
                    out.extend([m.w_axis.truncate(), m.transform_point3(t.tip)]);
                }
            }
            out
        })
        .collect();
    if spots.iter().all(Vec::is_empty) {
        return Err("there's nothing to draw in this model".into());
    }
    let focus = o.near.as_ref().map(|(b, m)| Ok::<_, String>((work.bone(b)?, m * rig.metre))).transpose()?;
    let home = |pose: &Pose| rig.hips().map_or(DVec3::ZERO, |h| pose.at(h)) * DVec3::new(1.0, 0.0, 1.0);
    let far = poses.iter().map(|(_, p)| home(p).distance(home(&poses[0].1))).fold(0.0, f64::max);
    let spot = |pose: &Pose, list: &[u32]| work.skin.as_ref().map_or(DVec3::ZERO, |s| s.middle(pose, list).as_dvec3());
    let follow = o.follow.unwrap_or(focus.is_none() && far > rig.height * 1.2);
    let (w, h) = (o.width as f64, o.height as f64);
    let cameras: Vec<Vec<Camera>> = poses
        .iter()
        .map(|(_, pose)| {
            o.views
                .iter()
                .map(|v| {
                    let [right, up, near] = v.axes(rig);
                    let mut cam = Camera { right, up, near, middle: [0.0; 2], scale: 1.0, size: [w, h] };
                    let close = focus.map(|(b, m)| (pose.at(b), m)).or_else(|| o.about.as_ref().map(|(l, m)| (spot(pose, l), m * rig.metre)));
                    if let Some((at, round)) = close {
                        cam.scale = w.min(h) / (round * 2.0);
                        cam.middle = [at.dot(right), at.dot(up)];
                        return cam;
                    }
                    let shift = |k: usize| if follow { home(&poses[k].1) } else { DVec3::ZERO };
                    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
                    let mut add = |p: DVec3| {
                        for (k, axis) in [right, up].into_iter().enumerate() {
                            low[k] = low[k].min(p.dot(axis));
                            high[k] = high[k].max(p.dot(axis));
                        }
                    };
                    for (k, s) in spots.iter().enumerate() {
                        s.iter().for_each(|p| add(*p - shift(k)));
                    }
                    if let Some(t) = &trail
                        && !follow
                    {
                        t.iter().for_each(|p| add(*p));
                    }
                    if *v != View::Top {
                        // The floor is always in the picture: how high a jump is shows against it.
                        low[1] = low[1].min(rig.floor);
                        high[1] = high[1].max(rig.floor);
                    }
                    let room = 0.08 * rig.height;
                    // Every side at one scale would make a wide move tiny from the front; each side
                    // has its own, the same on all frames.
                    cam.scale = (w / (high[0] - low[0] + room * 2.0)).min((h - 26.0) / (high[1] - low[1] + room * 2.0));
                    cam.middle = [(low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0 + 8.0 / cam.scale];
                    let own = if follow { home(pose) } else { DVec3::ZERO };
                    cam.middle[0] += own.dot(right);
                    cam.middle[1] += own.dot(up);
                    cam
                })
                .collect()
        })
        .collect();

    // ---- drawing, a frame on each thread ----
    let tiles: Vec<Mutex<Vec<RgbImage>>> = poses.iter().map(|_| Mutex::new(vec![])).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(poses.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((frame, pose)) = poses.get(k) else { break };
                    let skin: Vec<Vec<Vec3>> = body.parts.iter().map(|p| body.corners(p, pose, 1)).collect();
                    let held: Vec<(usize, Vec<Vec<Vec3>>)> = prop_parts
                        .iter()
                        .enumerate()
                        .filter_map(|(n, (p, t, rest, painter))| {
                            let m: DMat4 = props::place(rig, pose, p, clip, *frame as f64)? * t.stand;
                            let m = m.as_mat4();
                            Some((n, painter.parts.iter().map(|part| painter.corners(part, rest, 1).into_iter().map(|v| m.transform_point3(v)).collect()).collect()))
                        })
                        .collect();
                    let made = cameras[k]
                        .iter()
                        .zip(&o.views)
                        .map(|(cam, view)| {
                            let (cw, ch) = (o.width as usize * FINE, o.height as usize * FINE);
                            let mut c = Canvas { w: cw, h: ch, color: vec![[f32::NAN; 3]; cw * ch], depth: vec![f32::NEG_INFINITY; cw * ch] };
                            paper(&mut c, cam, rig, *view);
                            for (part, corners) in body.parts.iter().zip(&skin) {
                                let own = colors(part);
                                let material = part.surface.material.filter(|_| own.is_none()).and_then(|m| body.materials.get(m));
                                c.surface(cam, corners, &part.surface, material, own);
                            }
                            for (n, meshes) in &held {
                                let painter = &prop_parts[*n].3;
                                for (part, corners) in painter.parts.iter().zip(meshes) {
                                    c.surface(cam, corners, &part.surface, part.surface.material.and_then(|m| painter.materials.get(m)), None);
                                }
                            }
                            let mut img = c.finish();
                            let on = |p: DVec3| [cam.on(p)[0], cam.on(p)[1]];
                            if let Some(t) = &trail {
                                for pair in t.windows(2) {
                                    line(&mut img, on(pair[0]), on(pair[1]), 1.5, [150, 60, 210]);
                                }
                                for (f, p) in t.iter().enumerate() {
                                    let now = f as i32 == *frame;
                                    dot(&mut img, on(*p), if now { 5.0 } else { 2.0 }, if now { [255, 90, 200] } else { [150, 60, 210] });
                                }
                            }
                            if o.bones || !drawable {
                                draw_bones(&mut img, rig, pose, &on);
                            }
                            for l in work.limbs.iter().filter(|l| clip.pin_at(&l.id, *frame).is_some()) {
                                let at = on(pose.at(l.end));
                                for (a, b) in [([-6.0, -6.0], [6.0, 6.0]), ([-6.0, 6.0], [6.0, -6.0])] {
                                    line(&mut img, [at[0] + a[0], at[1] + a[1]], [at[0] + b[0], at[1] + b[1]], 2.0, side_color(l.side));
                                }
                            }
                            words(&mut img, [6, 6], if titles[k].len() > 6 { 1 } else { 2 }, &titles[k], INK);
                            let name = view.name();
                            words(&mut img, [o.width as i64 - 6 - name.len() as i64 * 6, 6], 1, &name, INK);
                            img
                        })
                        .collect();
                    *tiles[k].lock().unwrap() = made;
                }
            });
        }
    });

    // ---- the sheet ----
    let across = poses.len().min(if o.width >= 400 { 4 } else { 8 }) as u32;
    let bands = (poses.len() as u32).div_ceil(across);
    let gap = 3;
    let mut out = RgbImage::from_pixel(across * (o.width + gap) + gap, bands * o.views.len() as u32 * (o.height + gap) + gap, Rgb([90, 96, 106]));
    for (k, made) in tiles.into_iter().enumerate() {
        for (v, img) in made.into_inner().unwrap().into_iter().enumerate() {
            let (x, y) = (k as u32 % across, (k as u32 / across) * o.views.len() as u32 + v as u32);
            image::imageops::replace(&mut out, &img, (gap + x * (o.width + gap)) as i64, (gap + y * (o.height + gap)) as i64);
        }
    }
    let mut says = json!({ "clip": clip.name, "frames": o.frames, "sides": o.views.iter().map(|v| v.name()).collect::<Vec<_>>(), "grid": "half a metre; the dark line is the floor", "follows": follow });
    if !drawable {
        says["note"] = json!("The model's mesh is compressed, so only its bones are drawn.");
    }
    Ok((out, says))
}

/// The background: squares of half a metre, and the floor.
fn paper(c: &mut Canvas, cam: &Camera, rig: &Rig, view: View) {
    let square = 0.5 * rig.metre;
    let fine = FINE as f64;
    let from = |axis: usize, px: f64| (if axis == 0 { px / fine - cam.size[0] / 2.0 } else { cam.size[1] / 2.0 - px / fine }) / cam.scale + cam.middle[axis];
    let zero = if view == View::Top { 0.0 } else { rig.floor };
    let pixel = 1.0 / cam.scale;
    // Squares too small to see would only make it grey.
    let lines = square * cam.scale > 6.0;
    let edge = |v: f64| lines && (v / square - (v / square).round()).abs() * square < pixel * 0.5;
    let columns: Vec<bool> = (0..c.w).map(|x| edge(from(0, x as f64 + 0.5))).collect();
    for y in 0..c.h {
        let up = from(1, y as f64 + 0.5) - zero;
        let floor = view != View::Top && up.abs() < pixel;
        let under = view != View::Top && up < 0.0;
        for x in 0..c.w {
            let tone = if floor {
                0.12
            } else if edge(up) || columns[x] {
                0.78
            } else if under {
                0.88
            } else {
                1.0
            };
            c.color[y * c.w + x] = PAPER.map(|p| p * tone);
        }
    }
}

/// The picture on a frame under a grid of pixel numbers, and beside it the character's own points
/// drawn over it once it's posed.
pub fn reference(work: &Work, clip: &Clip, frame: i32) -> Result<(RgbImage, Value), String> {
    let p = clip.pictures.iter().find(|p| p.f == frame).ok_or_else(|| format!("there's no picture on frame {frame}: the picture operation puts one there"))?;
    let source = image::open(work.project.join(&p.file)).map_err(|e| format!("{} doesn't open: {e}", p.file))?.to_rgb8();
    let (w, h) = source.dimensions();
    // Big enough to read the numbers, small enough to look at.
    let scale = (900.0 / w.max(h) as f64).clamp(0.05, 3.0);
    let small = image::imageops::resize(&source, ((w as f64 * scale) as u32).max(1), ((h as f64 * scale) as u32).max(1), image::imageops::FilterType::Triangle);
    let every = [10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000].into_iter().find(|s| *s as f64 * scale >= 55.0).unwrap_or(5000);
    let mut grid = small.clone();
    for k in 0..=(w.max(h) / every) {
        let at = k as f64 * every as f64 * scale;
        for (a, b) in [([at, 0.0], [at, small.height() as f64]), ([0.0, at], [small.width() as f64, at])] {
            line(&mut grid, a, b, 1.0, [0, 200, 255]);
        }
    }
    for k in 0..=(w.max(h) / every) {
        let (at, text) = ((k as f64 * every as f64 * scale) as i64, (k * every).to_string());
        for (x, y) in [(at + 3, 3), (3, at + 3)] {
            for (dx, dy, c) in [(1, 1, [0, 0, 0]), (0, 0, [255, 255, 0])] {
                words(&mut grid, [x + dx, y + dy], 2, &text, c);
            }
        }
    }
    let mut says = json!({ "frame": frame, "file": p.file, "width": w, "height": h, "grid_every": every, "view": p.view });
    let Some(fit) = &p.fit else { return Ok((grid, says)) };
    let mut over = small;
    over.pixels_mut().for_each(|p| p.0 = p.0.map(|c| (c as u16 / 2 + 60) as u8));
    let pose = work.pose(clip, frame as f64);
    let marks = points::body_marks(&work.scene, &work.rig, &pose);
    let on = |v: DVec3| points::project(&work.rig, fit, v).map(|x| x * scale);
    let color = |n: &str| side_color(if n.starts_with("left") { Side::Left } else if n.starts_with("right") { Side::Right } else { Side::Center });
    for (a, b) in points::LINES {
        if let (Some(p), Some(q)) = (marks.get(points::POINTS[a]), marks.get(points::POINTS[b])) {
            line(&mut over, on(*p), on(*q), 3.0, color(points::POINTS[b]));
        }
    }
    for (n, v) in &p.points {
        dot(&mut over, [v[0] * scale, v[1] * scale], 5.0, [255, 255, 255]);
        dot(&mut over, [v[0] * scale, v[1] * scale], 3.0, color(n));
    }
    let mut out = RgbImage::new(grid.width() * 2 + 4, grid.height());
    image::imageops::replace(&mut out, &grid, 0, 0);
    image::imageops::replace(&mut out, &over, grid.width() as i64 + 4, 0);
    says["right"] = json!("the character's own points as lines, over the dots that were asked for");
    Ok((out, says))
}
