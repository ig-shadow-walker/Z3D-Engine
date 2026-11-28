//! Ribbons, after Ultra Elements' Ribbons.js:
//!
//! - **Trails** follow a moving point (comet tails, missiles, thrown rocks): 64 trails of 48
//!   points. Each frame they become camera-facing strips: a thin hot core, a wide glow round it,
//!   and (when a trail has `distortion`) a heat shimmer bending the scene behind.
//! - **Analytic ribbons** have their whole centreline computed by a spell's own vertex shader from
//!   t and four vec4s per ribbon (auroras, tendrils, orbiting streaks, beam threads); see
//!   `ribbon.wesl` for how such a shader is written, and `ribbon_helix.wesl` for a sample.
//!
//! ```ignore
//! // A trail behind a projectile:
//! let id = fx.trails.acquire()?;
//! let t = fx.trails.get_mut(id).unwrap();
//! t.width = 0.08;
//! t.color = LinearRgba::rgb(1.0, 0.5, 0.2);
//! // every frame:
//! fx.trails.push(id, pos);
//! // when it lands (it fades over fade_time):
//! fx.trails.release(id);
//!
//! // Analytic ribbons, made once when the spell sets up:
//! let set = fx.trails.add_ribbons(fx.shapes, RibbonsDesc::new("Tendrils", "embedded://my_pack/tendril.wesl").max(18).segments(40));
//! // per cast:
//! let r = fx.trails.ribbons(set).acquire()?;
//! let ribbon = fx.trails.ribbons(set).get_mut(r).unwrap();
//! ribbon.p0 = base.extend(seed);
//! ribbon.color = colour;
//! ```
//!
//! Distortion amounts are metres of apparent displacement at the strip's depth.

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::shapes::ATTRIBUTE_FX;
use super::{FxBlend, FxShapes, ShapeDesc, ShapeId, VfxSystems};

/// How many trails can be live at once.
pub const MAX_TRAILS: usize = 64;
/// How many points a trail keeps (`points * spacing` caps its length).
pub const POINTS: usize = 48;

const CORE_SHADER: &str = "embedded://z3d_engine/vfx/trail_core.wesl";
const GLOW_SHADER: &str = "embedded://z3d_engine/vfx/trail_glow.wesl";
const DISTORT_SHADER: &str = "embedded://z3d_engine/vfx/trail_distort.wesl";
/// An analytic ribbon's default look (a soft added core in its colour).
pub const RIBBON_SHADE: &str = "embedded://z3d_engine/vfx/ribbon_shade.wesl";
/// A sample analytic ribbon path (a rising helix), the pattern for spells' own.
pub const RIBBON_HELIX: &str = "embedded://z3d_engine/vfx/ribbon_helix.wesl";

/// One trail. Its look is set after [`Trails::acquire`] (which resets it to these defaults) and
/// may change every frame.
#[derive(Clone, Debug)]
pub struct Trail {
    /// The core's width at the head, in metres (0.06).
    pub width: f32,
    /// The core's brightness (4).
    pub intensity: f32,
    /// The glow's width, times the core's (6).
    pub glow: f32,
    /// The glow's brightness, as a share of the core's (0.3).
    pub glow_intensity: f32,
    /// Metres of heat shimmer (0: none).
    pub distortion: f32,
    /// 1: narrows to nothing at the tail; 0: the same width all along.
    pub taper: f32,
    /// Seconds a point takes to fade after it's pushed (0.4).
    pub fade_time: f32,
    /// Metres between kept points (0.08).
    pub spacing: f32,
    pub color: LinearRgba,
    active: bool,
    released: bool,
    generation: u32,
    head: usize,
    count: usize,
    last: Vec3,
    last_push: f32,
    /// xyz: position, w: when it was pushed.
    points: [Vec4; POINTS],
}

impl Default for Trail {
    fn default() -> Self {
        Trail {
            width: 0.06,
            intensity: 4.0,
            glow: 6.0,
            glow_intensity: 0.3,
            distortion: 0.0,
            taper: 1.0,
            fade_time: 0.4,
            spacing: 0.08,
            color: LinearRgba::WHITE,
            active: false,
            released: false,
            generation: 0,
            head: 0,
            count: 0,
            last: Vec3::ZERO,
            last_push: 0.0,
            points: [Vec4::ZERO; POINTS],
        }
    }
}

impl Trail {
    /// How many points it has.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Its i-th point from the head (0: the newest), with the time it was pushed.
    pub fn point(&self, i: usize) -> Vec4 {
        self.points[(self.head + POINTS - i) % POINTS]
    }
}

/// A trail's handle (stale once it's released and its slot reused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailId {
    slot: usize,
    generation: u32,
}

/// A set of analytic ribbons' handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RibbonSetId(usize);

/// A set of analytic ribbons to make: its path (the spell's vertex shader) and its looks.
#[derive(Clone, Debug)]
pub struct RibbonsDesc {
    pub name: String,
    /// How many ribbons can be live (16).
    pub max: usize,
    /// Segments along each (64).
    pub segments: usize,
    /// The vertex shader computing the centreline (`ribbon.wesl` shows how).
    pub path: String,
    /// Added light: a fragment shader taking `RibbonOut` ([`RIBBON_SHADE`] by default). `None`:
    /// no added light.
    pub emission: Option<String>,
    /// Blended colour (dark matter, smoke): a premultiplied fragment shader, if any.
    pub media: Option<String>,
    /// Heat shimmer: a fragment shader for a Refract shape (see `refract_scene`), if any.
    pub distortion: Option<String>,
}

impl RibbonsDesc {
    pub fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        RibbonsDesc { name: name.into(), max: 16, segments: 64, path: path.into(), emission: Some(RIBBON_SHADE.into()), media: None, distortion: None }
    }
    pub fn max(mut self, max: usize) -> Self {
        self.max = max;
        self
    }
    pub fn segments(mut self, segments: usize) -> Self {
        self.segments = segments;
        self
    }
    pub fn emission(mut self, shader: impl Into<String>) -> Self {
        self.emission = Some(shader.into());
        self
    }
    pub fn no_emission(mut self) -> Self {
        self.emission = None;
        self
    }
    pub fn media(mut self, shader: impl Into<String>) -> Self {
        self.media = Some(shader.into());
        self
    }
    pub fn distortion(mut self, shader: impl Into<String>) -> Self {
        self.distortion = Some(shader.into());
        self
    }
}

/// One analytic ribbon: four vec4s its path shader reads, and its colour.
#[derive(Clone, Debug)]
pub struct Ribbon {
    pub p0: Vec4,
    pub p1: Vec4,
    pub p2: Vec4,
    pub p3: Vec4,
    pub color: LinearRgba,
    pub intensity: f32,
    active: bool,
}

impl Default for Ribbon {
    fn default() -> Self {
        Ribbon { p0: Vec4::ZERO, p1: Vec4::ZERO, p2: Vec4::ZERO, p3: Vec4::ZERO, color: LinearRgba::WHITE, intensity: 1.0, active: false }
    }
}

/// A set of analytic ribbons sharing a path shader.
pub struct AnalyticRibbons {
    ribbons: Vec<Ribbon>,
    segments: usize,
    shapes: Vec<ShapeId>,
}

impl AnalyticRibbons {
    /// A free ribbon (reset: white, intensity 1, all four vec4s zero); `None` when all are live.
    pub fn acquire(&mut self) -> Option<usize> {
        let i = self.ribbons.iter().position(|r| !r.active)?;
        self.ribbons[i] = Ribbon { active: true, ..default() };
        Some(i)
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Ribbon> {
        self.ribbons.get_mut(i).filter(|r| r.active)
    }

    pub fn release(&mut self, i: usize) {
        if let Some(r) = self.ribbons.get_mut(i) {
            r.active = false;
        }
    }

    pub fn live(&self) -> usize {
        self.ribbons.iter().filter(|r| r.active).count()
    }

    /// Its shapes (media, emission, distortion, as made): their `params[1..]` are free for numbers
    /// every ribbon of the set shares (`params[0].x` is the segment count).
    pub fn shapes(&self) -> &[ShapeId] {
        &self.shapes
    }

    fn mesh(&self) -> Option<Mesh> {
        let live: Vec<&Ribbon> = self.ribbons.iter().filter(|r| r.active && r.intensity > 0.0).collect();
        if live.is_empty() {
            return None;
        }
        let per = (self.segments + 1) * 2;
        let mut m = Arrays::with_capacity(live.len() * per, 5);
        for (k, r) in live.iter().enumerate() {
            let c = r.color * r.intensity;
            for i in 0..=self.segments {
                let t = i as f32 / self.segments as f32;
                for side in [-1.0, 1.0] {
                    m.position.push(r.p0.truncate().to_array());
                    m.uv.push([t, side]);
                    m.fx[0].push(r.p0.to_array());
                    m.fx[1].push(r.p1.to_array());
                    m.fx[2].push(r.p2.to_array());
                    m.fx[3].push(r.p3.to_array());
                    m.fx[4].push([c.red, c.green, c.blue, 1.0]);
                }
            }
            strip_indices(&mut m.indices, (k * per) as u32, self.segments);
        }
        Some(m.into_mesh())
    }
}

/// Every trail and set of analytic ribbons.
#[derive(Resource)]
pub struct Trails {
    trails: Vec<Trail>,
    time: f32,
    shapes: Option<[ShapeId; 3]>,
    sets: Vec<AnalyticRibbons>,
}

impl Default for Trails {
    fn default() -> Self {
        Trails { trails: vec![Trail::default(); MAX_TRAILS], time: 0.0, shapes: None, sets: Vec::new() }
    }
}

impl Trails {
    /// A trail with the default look; `None` when all 64 are live. Released trails keep drawing
    /// until their newest point has faded.
    pub fn acquire(&mut self) -> Option<TrailId> {
        let slot = self.trails.iter().position(|t| !t.active)?;
        let generation = self.trails[slot].generation.wrapping_add(1);
        self.trails[slot] = Trail { active: true, generation, ..default() };
        Some(TrailId { slot, generation })
    }

    pub fn get_mut(&mut self, id: TrailId) -> Option<&mut Trail> {
        self.trails.get_mut(id.slot).filter(|t| t.active && !t.released && t.generation == id.generation)
    }

    pub fn get(&self, id: TrailId) -> Option<&Trail> {
        self.trails.get(id.slot).filter(|t| t.active && t.generation == id.generation)
    }

    /// Moves the trail's head to `p`; a new point is kept once it's `spacing` from the last.
    pub fn push(&mut self, id: TrailId, p: Vec3) {
        let time = self.time;
        let Some(t) = self.get_mut(id) else { return };
        if t.count > 0 && t.last.distance_squared(p) >= t.spacing * t.spacing {
            t.head = (t.head + 1) % POINTS;
            t.count = (t.count + 1).min(POINTS);
            t.last = p;
        } else if t.count == 0 {
            t.count = 1;
            t.last = p;
        }
        t.points[t.head] = p.extend(time);
        t.last_push = time;
    }

    /// Lets the trail go: it fades over its `fade_time`, then its slot is free.
    pub fn release(&mut self, id: TrailId) {
        if let Some(t) = self.get_mut(id) {
            t.released = true;
        }
    }

    /// How many trails are live (released ones still fading count).
    pub fn live(&self) -> usize {
        self.trails.iter().filter(|t| t.active).count()
    }

    /// Makes a set of analytic ribbons (once, when an effect sets up).
    pub fn add_ribbons(&mut self, shapes: &mut FxShapes, desc: RibbonsDesc) -> RibbonSetId {
        let set = AnalyticRibbons { ribbons: vec![Ribbon::default(); desc.max], segments: desc.segments.max(1), shapes: Vec::new() };
        let mut ids = Vec::new();
        let mut add = |label: &str, shader: &Option<String>, blend: FxBlend| {
            if let Some(shader) = shader {
                let mut d = ShapeDesc::new(format!("{} ({label})", desc.name), placeholder(5), shader.clone(), blend);
                d.vertex = Some(desc.path.clone());
                let id = shapes.add(d);
                shapes.get_mut(id).params[0] = Vec4::new(desc.segments.max(1) as f32, 0.0, 0.0, 0.0);
                ids.push(id);
            }
        };
        add("media", &desc.media, FxBlend::Premultiplied);
        add("emission", &desc.emission, FxBlend::Add);
        add("distortion", &desc.distortion, FxBlend::Refract);
        self.sets.push(AnalyticRibbons { shapes: ids, ..set });
        RibbonSetId(self.sets.len() - 1)
    }

    /// A set of analytic ribbons.
    pub fn ribbons(&mut self, set: RibbonSetId) -> &mut AnalyticRibbons {
        &mut self.sets[set.0]
    }

    /// Moves time on and frees released trails that have faded.
    pub fn step(&mut self, dt: f32) {
        self.time += dt;
        let now = self.time;
        for t in &mut self.trails {
            if t.active && t.released && now - t.last_push > t.fade_time {
                t.active = false;
            }
        }
    }

    /// The trails' strips, as one mesh: `None` when none has two points.
    fn mesh(&self) -> Option<(Mesh, bool)> {
        let mut m = Arrays::with_capacity(MAX_TRAILS * 8, 3);
        let mut distorts = false;
        let mut base = 0u32;
        for t in self.trails.iter().filter(|t| t.active && t.count >= 2) {
            let n = t.count;
            let c = t.color * t.intensity;
            distorts |= t.distortion > 0.0;
            for i in 0..n {
                let p = t.point(i);
                let tangent = t.point(i.saturating_sub(1)).truncate() - t.point((i + 1).min(n - 1)).truncate();
                let u = i as f32 / (n - 1) as f32;
                let fade = (1.0 - (self.time - p.w) / t.fade_time.max(1e-3)).clamp(0.0, 1.0);
                let width = t.width * (1.0 - u * t.taper);
                let cap = smoothstep(0.0, 2.0, i as f32);
                for side in [-1.0, 1.0] {
                    m.position.push(p.truncate().to_array());
                    m.uv.push([u, side]);
                    m.fx[0].push(tangent.extend(width).to_array());
                    m.fx[1].push([c.red, c.green, c.blue, t.glow_intensity]);
                    m.fx[2].push([fade * fade, t.glow, cap, t.distortion]);
                }
            }
            strip_indices(&mut m.indices, base, n - 1);
            base += (n * 2) as u32;
        }
        if m.indices.is_empty() { None } else { Some((m.into_mesh(), distorts)) }
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A strip's vertex arrays.
struct Arrays {
    position: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    fx: Vec<Vec<[f32; 4]>>,
    indices: Vec<u32>,
}

impl Arrays {
    fn with_capacity(n: usize, fx: usize) -> Self {
        Arrays { position: Vec::with_capacity(n), uv: Vec::with_capacity(n), fx: (0..fx).map(|_| Vec::with_capacity(n)).collect(), indices: Vec::with_capacity(n * 3) }
    }

    fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.position);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        for (i, data) in self.fx.into_iter().enumerate() {
            mesh.insert_attribute(ATTRIBUTE_FX[i], data);
        }
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

/// A (count + 1) x 2 vertex strip's triangles.
fn strip_indices(indices: &mut Vec<u32>, base: u32, segments: usize) {
    for i in 0..segments as u32 {
        let a = base + i * 2;
        indices.extend_from_slice(&[a, a + 1, a + 2, a + 1, a + 3, a + 2]);
    }
}

/// A mesh with the right attributes and nothing visible (shapes need one to start with).
fn placeholder(fx: usize) -> Mesh {
    let mut m = Arrays::with_capacity(4, fx);
    for _ in 0..4 {
        m.position.push([0.0; 3]);
        m.uv.push([0.0; 2]);
        for f in &mut m.fx {
            f.push([0.0; 4]);
        }
    }
    strip_indices(&mut m.indices, 0, 1);
    m.into_mesh()
}

/// Builds the trails' and ribbons' meshes for this frame.
fn draw_trails(time: Res<Time>, mut trails: ResMut<Trails>, mut shapes: ResMut<FxShapes>) {
    trails.step(time.delta_secs());
    let ids = *trails.shapes.get_or_insert_with(|| {
        let mut add = |name: &str, shader: &str, vertex: &str, blend: FxBlend| {
            let mut d = ShapeDesc::new(name, placeholder(3), shader, blend);
            d.vertex = Some(vertex.into());
            shapes.add(d)
        };
        [
            add("Trails (core)", CORE_SHADER, CORE_SHADER, FxBlend::Add),
            add("Trails (glow)", GLOW_SHADER, GLOW_SHADER, FxBlend::Add),
            add("Trails (shimmer)", DISTORT_SHADER, GLOW_SHADER, FxBlend::Refract),
        ]
    });
    match trails.mesh() {
        Some((mesh, distorts)) => {
            for (k, id) in ids.into_iter().enumerate() {
                let shape = shapes.get_mut(id);
                shape.visible = k < 2 || distorts;
                if shape.visible {
                    shape.set_mesh(mesh.clone());
                }
            }
        }
        None => {
            for id in ids {
                shapes.get_mut(id).visible = false;
            }
        }
    }
    for set in &trails.sets {
        let mesh = set.mesh();
        for &id in &set.shapes {
            let shape = shapes.get_mut(id);
            shape.visible = mesh.is_some();
            if let Some(m) = &mesh {
                shape.set_mesh(m.clone());
            }
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    embedded_asset!(app, "trail_core.wesl");
    embedded_asset!(app, "trail_glow.wesl");
    embedded_asset!(app, "trail_distort.wesl");
    embedded_asset!(app, "ribbon_shade.wesl");
    embedded_asset!(app, "ribbon_helix.wesl");
    bevy::shader::load_shader_library!(app, "ribbon.wesl");
    app.init_resource::<Trails>().add_systems(Update, draw_trails.in_set(VfxSystems::Simulate));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_kept_a_spacing_apart_and_fade_after_release() {
        let mut trails = Trails::default();
        let id = trails.acquire().unwrap();
        trails.get_mut(id).unwrap().spacing = 0.5;
        for i in 0..20 {
            trails.step(0.01);
            trails.push(id, Vec3::new(i as f32 * 0.1, 0.0, 0.0));
        }
        // 1.9 m of travel at 0.5 m spacing: the first point and three more, plus the moving head.
        let t = trails.get(id).unwrap();
        assert_eq!(t.len(), 4);
        assert!((t.point(0).x - 1.9).abs() < 1e-5, "the head follows the point");
        assert!(trails.mesh().is_some());
        trails.release(id);
        trails.step(0.2);
        assert_eq!(trails.live(), 1, "still fading");
        trails.step(0.3);
        assert_eq!(trails.live(), 0);
        assert!(trails.get_mut(id).is_none());
    }

    #[test]
    fn slots_are_reused_and_old_handles_go_stale() {
        let mut trails = Trails::default();
        let ids: Vec<TrailId> = (0..MAX_TRAILS).map(|_| trails.acquire().unwrap()).collect();
        assert!(trails.acquire().is_none());
        trails.release(ids[3]);
        trails.step(1.0);
        let again = trails.acquire().unwrap();
        assert_eq!(again.slot, 3);
        assert!(trails.get_mut(ids[3]).is_none(), "the released handle no longer reaches the slot");
        assert!(trails.get_mut(again).is_some());
    }

    #[test]
    fn a_trail_wraps_round_its_ring() {
        let mut trails = Trails::default();
        let id = trails.acquire().unwrap();
        trails.get_mut(id).unwrap().spacing = 0.0;
        for i in 0..(POINTS + 10) {
            trails.push(id, Vec3::splat(i as f32));
        }
        let t = trails.get(id).unwrap();
        assert_eq!(t.len(), POINTS);
        assert_eq!(t.point(0).x, (POINTS + 9) as f32);
        assert_eq!(t.point(POINTS - 1).x, 10.0);
    }

    #[test]
    fn ribbons_only_draw_while_live() {
        let mut shapes = FxShapes::default();
        let mut trails = Trails::default();
        let set = trails.add_ribbons(&mut shapes, RibbonsDesc::new("Test", RIBBON_HELIX).max(2).segments(8));
        assert_eq!(shapes.len(), 1);
        let a = trails.ribbons(set).acquire().unwrap();
        let _b = trails.ribbons(set).acquire().unwrap();
        assert!(trails.ribbons(set).acquire().is_none());
        assert_eq!(trails.ribbons(set).mesh().unwrap().count_vertices(), 2 * 9 * 2);
        trails.ribbons(set).release(a);
        assert_eq!(trails.ribbons(set).mesh().unwrap().count_vertices(), 9 * 2);
    }
}
