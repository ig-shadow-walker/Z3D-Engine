//! Gas-grid fluids: fire balls, smoke, lava steam, toxic clouds, after Ultra Elements'
//! FluidVolume.js. A domain is an axis-aligned box of cubic voxels holding velocity, temperature,
//! fuel and soot, simulated on the CPU (on the compute threads) and raymarched on the GPU.
//!
//! Each step (dt at most 1/30 s), as the original's GPU passes:
//! 1. advect: semi-Lagrangian, an RK2 backtrace, following the domain's own motion;
//! 2. correct: MacCormack, clamped to the departure cell's extremes (no overshoot);
//! 3. curl: vorticity;
//! 4. react: sources, combustion (fuel + heat -> heat, soot, expansion), cooling, buoyancy (heat
//!    up, soot down), vorticity confinement, turbulence, the particle pool's forces, damping;
//! 5. diverge, 6. Jacobi pressure (warm-started), 7. project: the floor (world y < 0) and an
//!    optional sphere are solid, the other faces open air;
//! 8. light, at half resolution: the sun's and sky's optical depth, occupancy and the fire's own
//!    light (what lights the smoke orange from inside).
//!
//! The render marches the box from the camera to its exit or the scene's depth: Kirchhoff
//! emission (`blackbody(T)`), soot that scatters the sun (Henyey-Greenstein, with multiple
//! scattering octaves), the sky and the fire light, sub-grid curl detail and Worley cell detail.
//!
//! ```ignore
//! let Some(id) = fluids.acquire(FluidAcquire { size: Vec3::new(8.5, 10.0, 8.5), ..default() }) else { return };
//! let d = fluids.get_mut(id);
//! d.position = Vec3::new(x, 0.5 * d.size().y - d.h(), z);
//! d.emission = 6.5;
//! d.emit(&FluidSource { pos, radius: 1.3, fuel: 2.0, temp: 1.05, burst: true, radial: 7.0, coupling: 400.0, ..default() });
//! // ... every frame for a continuous source; d.heat() drives lights; fluids.release(id) when done.
//! ```

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{ComputeTaskPool, TaskPool};

use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/fluid.wesl";

/// Sources a domain takes in a frame.
pub const MAX_SRC: usize = 8;

/// A sphere of fuel, heat, soot and motion poured into a domain this frame.
#[derive(Clone, Copy, Debug)]
pub struct FluidSource {
    pub pos: Vec3,
    pub radius: f32,
    pub fuel: f32,
    /// Temperature (1 = the flame temperature, `FluidDomain::temperature`).
    pub temp: f32,
    pub soot: f32,
    /// Velocity the gas is pulled towards.
    pub vel: Vec3,
    /// Outward speed added to `vel`.
    pub radial: f32,
    /// 0..1: how lumpy and flickering it is (noise scrolling up through it).
    pub noise: f32,
    /// The noise's frequency (1/m).
    pub noise_scale: f32,
    pub seed: f32,
    /// 1/s pull of the velocity towards `vel` + radial (large: set).
    pub coupling: f32,
    /// Values are "at least" this (a one-shot fill); otherwise they are per second.
    pub burst: bool,
}

impl Default for FluidSource {
    fn default() -> Self {
        FluidSource { pos: Vec3::ZERO, radius: 0.5, fuel: 0.0, temp: 0.0, soot: 0.0, vel: Vec3::ZERO, radial: 0.0, noise: 0.0, noise_scale: 1.0, seed: 0.0, coupling: 0.0, burst: false }
    }
}

/// What to ask [`FluidVolumes::acquire`] for.
#[derive(Clone, Copy, Debug)]
pub struct FluidAcquire {
    /// Metres (rounded to whole voxels).
    pub size: Vec3,
    /// Voxels along the longest axis (`FluidVolumes::res` when `None`).
    pub res: Option<u32>,
    /// World centre.
    pub position: Option<Vec3>,
}

impl Default for FluidAcquire {
    fn default() -> Self {
        FluidAcquire { size: Vec3::splat(4.0), res: None, position: None }
    }
}

/// A domain's number in [`FluidVolumes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FluidId(pub usize);

type V4 = [f32; 4];

/// One domain: its settings (the original's sim and look fields, in snake case) and its grids.
pub struct FluidDomain {
    // --- sim ---
    pub ignition: f32,
    pub burn_rate: f32,
    pub heat_per_fuel: f32,
    pub soot_yield: f32,
    pub expansion: f32,
    pub cooling: f32,
    pub radiative: f32,
    pub soot_decay: f32,
    pub fuel_decay: f32,
    pub buoyancy: f32,
    pub soot_weight: f32,
    pub vorticity: f32,
    pub force_coupling: f32,
    pub damping: f32,
    /// m/s² of curl-noise push on hot gas (0: off).
    pub turbulence: f32,
    /// Tiles per metre of that noise.
    pub turbulence_freq: f32,
    /// Soot radiates heat away: sooty gas chills into dark lanes.
    pub soot_cool: f32,
    /// Units a second soot thins from its edges.
    pub soot_erode: f32,
    // --- look ---
    pub emission: f32,
    /// Kelvin at temperature 1.
    pub temperature: f32,
    pub tint: Vec3,
    /// Soot's albedo.
    pub soot_color: Vec3,
    pub soot_density: f32,
    pub flame_density: f32,
    pub fuel_density: f32,
    /// 0..1: black flame (hot gas absorbs instead of glowing).
    pub absorb: f32,
    /// Henyey-Greenstein g.
    pub g: f32,
    pub sun: f32,
    pub sky: f32,
    pub fire_light: f32,
    /// Sub-grid displacement (voxels).
    pub upres: f32,
    /// Its feature size (voxels).
    pub upres_scale: f32,
    /// Fade towards the open faces (voxels).
    pub edge_fade: f32,
    pub visible: bool,
    /// Cell detail: tiles per metre (0: off).
    pub detail_freq: f32,
    pub detail_erode: f32,
    pub detail_heat: f32,
    /// Where the cell pattern is centred (it should ride the gas).
    pub detail_center: Vec3,
    /// Metres over which density ramps in from the camera.
    pub near_fade: f32,
    /// 0: grey; above 0 the gas's colour deepens with depth.
    pub chroma: f32,
    /// Extinction (1/m) below which gas is skipped as empty.
    pub empty_below: f32,
    /// March spacing scale.
    pub step_scale: f32,
    // --- placement ---
    /// World centre: move it to follow a source (advection compensates).
    pub position: Vec3,
    /// A solid sphere in the sim: world centre and radius (w = 0: none).
    pub obstacle: Vec4,

    active: bool,
    fresh: bool,
    dim: UVec3,
    tiles: UVec2,
    cdim: UVec3,
    ctiles: UVec2,
    h: f32,
    size: Vec3,
    origin: Vec3,
    last_origin: Vec3,
    heat: f32,
    fuel_pool: f32,
    dt: f32,
    sources: Vec<FluidSource>,
    // grids: velocity (xyz), scalars (temperature, fuel, soot, expansion)
    v: Vec<V4>,
    s: Vec<V4>,
    v2: Vec<V4>,
    s2: Vec<V4>,
    tv: Vec<V4>,
    ts: Vec<V4>,
    curl: Vec<V4>,
    p: Vec<f32>,
    p2: Vec<f32>,
    rhs: Vec<f32>,
    light: Vec<V4>,
    shape: Option<ShapeId>,
    images: Option<(Handle<Image>, Handle<Image>)>,
}

impl FluidDomain {
    fn new() -> Self {
        let mut d = FluidDomain {
            ignition: 0.0,
            burn_rate: 0.0,
            heat_per_fuel: 0.0,
            soot_yield: 0.0,
            expansion: 0.0,
            cooling: 0.0,
            radiative: 0.0,
            soot_decay: 0.0,
            fuel_decay: 0.0,
            buoyancy: 0.0,
            soot_weight: 0.0,
            vorticity: 0.0,
            force_coupling: 0.0,
            damping: 0.0,
            turbulence: 0.0,
            turbulence_freq: 0.0,
            soot_cool: 0.0,
            soot_erode: 0.0,
            emission: 0.0,
            temperature: 0.0,
            tint: Vec3::ONE,
            soot_color: Vec3::ZERO,
            soot_density: 0.0,
            flame_density: 0.0,
            fuel_density: 0.0,
            absorb: 0.0,
            g: 0.0,
            sun: 0.0,
            sky: 0.0,
            fire_light: 0.0,
            upres: 0.0,
            upres_scale: 0.0,
            edge_fade: 0.0,
            visible: true,
            detail_freq: 0.0,
            detail_erode: 0.0,
            detail_heat: 0.0,
            detail_center: Vec3::ZERO,
            near_fade: 0.0,
            chroma: 0.0,
            empty_below: 0.0,
            step_scale: 1.0,
            position: Vec3::ZERO,
            obstacle: Vec4::ZERO,
            active: false,
            fresh: true,
            dim: UVec3::splat(8),
            tiles: UVec2::ONE,
            cdim: UVec3::splat(4),
            ctiles: UVec2::ONE,
            h: 0.1,
            size: Vec3::ONE,
            origin: Vec3::ZERO,
            last_origin: Vec3::ZERO,
            heat: 0.0,
            fuel_pool: 0.0,
            dt: 1.0 / 60.0,
            sources: Vec::with_capacity(MAX_SRC),
            v: Vec::new(),
            s: Vec::new(),
            v2: Vec::new(),
            s2: Vec::new(),
            tv: Vec::new(),
            ts: Vec::new(),
            curl: Vec::new(),
            p: Vec::new(),
            p2: Vec::new(),
            rhs: Vec::new(),
            light: Vec::new(),
            shape: None,
            images: None,
        };
        d.defaults();
        d
    }

    /// The original's DEFAULTS.
    fn defaults(&mut self) {
        self.ignition = 0.3;
        self.burn_rate = 3.0;
        self.heat_per_fuel = 0.8;
        self.soot_yield = 0.5;
        self.expansion = 1.0;
        self.cooling = 0.5;
        self.radiative = 0.25;
        self.soot_decay = 0.12;
        self.fuel_decay = 0.3;
        self.buoyancy = 5.0;
        self.soot_weight = 0.4;
        self.vorticity = 6.0;
        self.force_coupling = 1.0;
        self.damping = 0.15;
        self.emission = 4.0;
        self.temperature = 1900.0;
        self.soot_density = 3.0;
        self.flame_density = 0.35;
        self.fuel_density = 0.0;
        self.absorb = 0.0;
        self.g = 0.45;
        self.sun = 1.0;
        self.sky = 1.0;
        self.fire_light = 0.5;
        self.upres = 1.4;
        self.upres_scale = 4.0;
        self.edge_fade = 5.0;
        self.visible = true;
        self.turbulence = 0.0;
        self.turbulence_freq = 0.5;
        self.soot_cool = 0.0;
        self.soot_erode = 0.0;
        self.detail_freq = 0.0;
        self.detail_erode = 0.0;
        self.detail_heat = 0.0;
        self.near_fade = 0.4;
        self.empty_below = 0.0;
        self.step_scale = 1.0;
        self.chroma = 0.0;
        self.tint = Vec3::ONE;
        self.soot_color = Vec3::new(0.13, 0.12, 0.11);
        self.detail_center = Vec3::ZERO;
        self.obstacle = Vec4::ZERO;
    }

    /// Pours a source in this frame (call every frame for a continuous one; up to 8 a frame).
    pub fn emit(&mut self, s: &FluidSource) {
        if !self.active || self.sources.len() >= MAX_SRC {
            return;
        }
        self.sources.push(*s);
        // The CPU mirror of the heat budget (drives lights): the soft sphere's effective volume.
        let r = s.radius;
        let vol = 1.6 * r * r * r * (1.0 - 0.5 * s.noise);
        let k = if s.burst { 1.0 } else { self.dt };
        self.fuel_pool += s.fuel * vol * k;
        self.heat += s.temp * vol * k * 0.5;
    }

    /// Empties the fields (next frame).
    pub fn clear(&mut self) {
        self.fresh = true;
    }

    /// An estimate of the domain's heat (temperature · m³), for driving lights.
    pub fn heat(&self) -> f32 {
        self.heat
    }

    /// The box's size in metres (whole voxels).
    pub fn size(&self) -> Vec3 {
        self.size
    }

    /// A voxel's size in metres.
    pub fn h(&self) -> f32 {
        self.h
    }

    /// Voxels along each axis.
    pub fn dim(&self) -> UVec3 {
        self.dim
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    fn cells(&self) -> usize {
        (self.dim.x * self.dim.y * self.dim.z) as usize
    }

    fn resize(&mut self) {
        let n = self.cells();
        let c = (self.cdim.x * self.cdim.y * self.cdim.z) as usize;
        for g in [&mut self.v, &mut self.s, &mut self.v2, &mut self.s2, &mut self.tv, &mut self.ts, &mut self.curl] {
            g.clear();
            g.resize(n, [0.0; 4]);
        }
        for g in [&mut self.p, &mut self.p2, &mut self.rhs] {
            g.clear();
            g.resize(n, 0.0);
        }
        self.light.clear();
        self.light.resize(c, [0.0; 4]);
    }

    fn zero(&mut self) {
        for g in [&mut self.v, &mut self.s, &mut self.v2, &mut self.s2, &mut self.tv, &mut self.ts, &mut self.curl, &mut self.light] {
            g.fill([0.0; 4]);
        }
        for g in [&mut self.p, &mut self.p2, &mut self.rhs] {
            g.fill(0.0);
        }
        self.fresh = false;
    }
}

/// The CPU copies of the baked noise the sim samples (sources' lumps, turbulence).
struct Tables {
    n: usize,
    noise: Vec<u8>,
    curl: Vec<u8>,
}

impl Tables {
    fn new() -> Self {
        let n = 64;
        Tables { n, noise: super::bake::bake_noise(n), curl: super::bake::bake_curl(n) }
    }

    /// Trilinear, repeating, the texture's channels 0..1.
    fn sample(&self, data: &[u8], p: Vec3) -> Vec4 {
        let n = self.n;
        let q = p * n as f32 - 0.5;
        let i = q.floor();
        let f = q - i;
        let wrap = |x: f32| (x as i64).rem_euclid(n as i64) as usize;
        let mut out = Vec4::ZERO;
        for c in 0..8 {
            let (ox, oy, oz) = ((c & 1) as f32, ((c >> 1) & 1) as f32, (c >> 2) as f32);
            let w = (if ox > 0.0 { f.x } else { 1.0 - f.x }) * (if oy > 0.0 { f.y } else { 1.0 - f.y }) * (if oz > 0.0 { f.z } else { 1.0 - f.z });
            let o = ((wrap(i.z + oz) * n + wrap(i.y + oy)) * n + wrap(i.x + ox)) * 4;
            out += Vec4::new(data[o] as f32, data[o + 1] as f32, data[o + 2] as f32, data[o + 3] as f32) * w;
        }
        out / 255.0
    }

    fn noise3(&self, p: Vec3) -> f32 {
        self.sample(&self.noise, p).x
    }

    fn curl3(&self, p: Vec3) -> Vec3 {
        self.sample(&self.curl, p).truncate() * 2.0 - 1.0
    }
}

/// Every gas-grid domain.
#[derive(Resource)]
pub struct FluidVolumes {
    /// Voxels along a domain's longest axis by default (the original: 32 / 48 / 64 / 96 by
    /// quality; the CPU sim's cost grows with the cube of it).
    pub res: u32,
    /// Jacobi pressure iterations a step.
    pub iterations: u32,
    /// Render step, in voxels.
    pub step_voxels: f32,
    /// Most steps a ray takes.
    pub max_steps: u32,
    domains: Vec<FluidDomain>,
    atlas: (UVec2, UVec2),
    tables: Option<Tables>,
    bytes: Vec<u8>,
    light_bytes: Vec<u8>,
}

impl Default for FluidVolumes {
    fn default() -> Self {
        FluidVolumes::new(40, 2)
    }
}

/// The tiles a grid of `n` voxels takes in a W x H atlas, if it fits.
fn tile_layout(n: UVec3, size: UVec2) -> Option<UVec2> {
    let tx = size.x / n.x;
    let ty = size.y / n.y;
    if tx < 1 || ty < 1 {
        return None;
    }
    let tiles_x = tx.min(n.z);
    let tiles_y = n.z.div_ceil(tiles_x);
    (tiles_y <= ty).then_some(UVec2::new(tiles_x, tiles_y))
}

fn atlas_size(n: u32) -> UVec2 {
    let t = (n as f32).sqrt().ceil() as u32;
    UVec2::new(t * n, n.div_ceil(t) * n)
}

impl FluidVolumes {
    /// `res` voxels on a domain's longest axis by default, `slots` domains at a time.
    pub fn new(res: u32, slots: usize) -> Self {
        // Elongated boxes may ask for more voxels than `res` if they fit the atlas.
        let atlas = (atlas_size(res), atlas_size(res.div_ceil(2)));
        FluidVolumes { res, iterations: 14, step_voxels: 1.15, max_steps: 80, domains: (0..slots).map(|_| FluidDomain::new()).collect(), atlas, tables: None, bytes: Vec::new(), light_bytes: Vec::new() }
    }

    /// Picks voxel counts for a box of `size` metres with `res` voxels on its longest axis.
    fn layout(&self, d: &mut FluidDomain, size: Vec3, res: u32) -> bool {
        let big = size.max_element();
        let mut r = res.max(8) as i32;
        while r >= 8 {
            let h = big / r as f32;
            let n = UVec3::new((size.x / h).round().max(4.0) as u32, (size.y / h).round().max(4.0) as u32, (size.z / h).round().max(4.0) as u32);
            let c = UVec3::new(n.x.div_ceil(2), n.y.div_ceil(2), n.z.div_ceil(2));
            if let (Some(t), Some(ct)) = (tile_layout(n, self.atlas.0), tile_layout(c, self.atlas.1)) {
                d.dim = n;
                d.tiles = t;
                d.cdim = c;
                d.ctiles = ct;
                d.h = h;
                d.size = n.as_vec3() * h;
                d.resize();
                return true;
            }
            r -= 2;
        }
        false
    }

    /// A free domain of `size` metres, its fields empty and its settings the defaults; `None`
    /// when every one is in use.
    pub fn acquire(&mut self, a: FluidAcquire) -> Option<FluidId> {
        let i = self.domains.iter().position(|d| !d.active)?;
        let mut d = std::mem::replace(&mut self.domains[i], FluidDomain::new());
        let fits = self.layout(&mut d, a.size, a.res.unwrap_or(self.res));
        if fits {
            d.defaults();
            if let Some(p) = a.position {
                d.position = p;
            }
            d.active = true;
            d.fresh = true;
            d.sources.clear();
            d.heat = 0.0;
            d.fuel_pool = 0.0;
        }
        self.domains[i] = d;
        if self.tables.is_none() {
            self.tables = Some(Tables::new());
        }
        fits.then_some(FluidId(i))
    }

    pub fn get(&self, id: FluidId) -> &FluidDomain {
        &self.domains[id.0]
    }

    pub fn get_mut(&mut self, id: FluidId) -> &mut FluidDomain {
        &mut self.domains[id.0]
    }

    /// Pours a source into a domain this frame.
    pub fn emit(&mut self, id: FluidId, source: &FluidSource) {
        self.domains[id.0].emit(source);
    }

    /// Empties a domain's fields.
    pub fn clear(&mut self, id: FluidId) {
        self.domains[id.0].clear();
    }

    /// Gives a domain back to the pool.
    pub fn release(&mut self, id: FluidId) {
        let d = &mut self.domains[id.0];
        d.active = false;
        d.sources.clear();
    }

    /// Whether any domain is in use.
    pub fn any_active(&self) -> bool {
        self.domains.iter().any(|d| d.active)
    }

    /// Moves every domain on by `dt` (at most 1/30 s a step) and works out its light. `force`
    /// is the shared force field at a point and velocity (the particle pool's).
    pub fn step(&mut self, dt: f32, time: f32, sun_dir: Vec3, force: &(dyn Fn(Vec3, Vec3) -> Vec3 + Sync)) {
        let dt = dt.min(1.0 / 30.0);
        if self.tables.is_none() && self.any_active() {
            self.tables = Some(Tables::new());
        }
        let Some(tables) = self.tables.as_ref() else { return };
        for d in &mut self.domains {
            d.dt = dt;
            if !d.active {
                continue;
            }
            if d.fresh {
                d.zero();
                d.origin = d.position - d.size * 0.5;
                d.last_origin = d.origin;
            }
            if dt > 0.0 {
                sim_step(d, dt, time, self.iterations, tables, force);
            }
            d.sources.clear();
            d.origin = d.position - d.size * 0.5;
            light_pass(d, sun_dir);
        }
    }
}

/// Runs `f(z, layer)` over each z-slice of `out` on the compute threads.
fn par_slices<T: Send>(out: &mut [T], slice: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let nz = out.len() / slice.max(1);
    let pool = ComputeTaskPool::get_or_init(TaskPool::default);
    let threads = pool.thread_num().max(1);
    if threads == 1 || nz < 4 {
        for (z, layer) in out.chunks_mut(slice).enumerate() {
            f(z, layer);
        }
        return;
    }
    let per = nz.div_ceil(threads * 2).max(1);
    let f = &f;
    pool.scope(|s| {
        for (ci, chunk) in out.chunks_mut(slice * per).enumerate() {
            s.spawn(async move {
                for (zi, layer) in chunk.chunks_mut(slice).enumerate() {
                    f(ci * per + zi, layer);
                }
            });
        }
    });
}

/// The same over two grids at once.
fn par_slices2<T: Send>(a: &mut [T], b: &mut [T], slice: usize, f: impl Fn(usize, &mut [T], &mut [T]) + Sync) {
    let nz = a.len() / slice.max(1);
    let pool = ComputeTaskPool::get_or_init(TaskPool::default);
    let threads = pool.thread_num().max(1);
    if threads == 1 || nz < 4 {
        for (z, (la, lb)) in a.chunks_mut(slice).zip(b.chunks_mut(slice)).enumerate() {
            f(z, la, lb);
        }
        return;
    }
    let per = nz.div_ceil(threads * 2).max(1);
    let f = &f;
    pool.scope(|s| {
        for (ci, (ca, cb)) in a.chunks_mut(slice * per).zip(b.chunks_mut(slice * per)).enumerate() {
            s.spawn(async move {
                for (zi, (la, lb)) in ca.chunks_mut(slice).zip(cb.chunks_mut(slice)).enumerate() {
                    f(ci * per + zi, la, lb);
                }
            });
        }
    });
}

/// A grid's shape, for lookups.
#[derive(Clone, Copy)]
struct Grid {
    n: IVec3,
    dim: Vec3,
}

impl Grid {
    fn new(n: UVec3) -> Self {
        Grid { n: n.as_ivec3(), dim: n.as_vec3() }
    }

    #[inline]
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        ((z * self.n.y + y) * self.n.x + x) as usize
    }

    #[inline]
    fn outside(&self, v: IVec3) -> bool {
        v.x < 0 || v.y < 0 || v.z < 0 || v.x >= self.n.x || v.y >= self.n.y || v.z >= self.n.z
    }

    /// The voxel's value, clamped to the grid.
    #[inline]
    fn fetch(&self, g: &[V4], v: IVec3) -> Vec4 {
        let c = v.clamp(IVec3::ZERO, self.n - 1);
        Vec4::from_array(g[self.index(c.x, c.y, c.z)])
    }

    /// Trilinear between voxel centres (at i + 0.5), clamped inside.
    #[inline]
    fn sample(&self, g: &[V4], p: Vec3) -> Vec4 {
        let q = p.clamp(Vec3::splat(0.5), self.dim - 0.5) - 0.5;
        let i = q.floor();
        let f = q - i;
        let i = i.as_ivec3();
        let j = (i + 1).min(self.n - 1);
        let at = |x: i32, y: i32, z: i32| Vec4::from_array(g[self.index(x, y, z)]);
        let c00 = at(i.x, i.y, i.z).lerp(at(j.x, i.y, i.z), f.x);
        let c10 = at(i.x, j.y, i.z).lerp(at(j.x, j.y, i.z), f.x);
        let c01 = at(i.x, i.y, j.z).lerp(at(j.x, i.y, j.z), f.x);
        let c11 = at(i.x, j.y, j.z).lerp(at(j.x, j.y, j.z), f.x);
        c00.lerp(c10, f.y).lerp(c01.lerp(c11, f.y), f.z)
    }

    /// Open boundary: still air outside the box (a one-voxel fade).
    #[inline]
    fn sample_open(&self, g: &[V4], p: Vec3) -> Vec4 {
        let o = (-p).max(p - self.dim).max(Vec3::ZERO);
        let w = (1.0 - o.max_element()).clamp(0.0, 1.0);
        if w > 0.0 { self.sample(g, p) * w } else { Vec4::ZERO }
    }
}

/// What's solid: below the floor (world y < 0), and inside the obstacle sphere.
#[derive(Clone, Copy)]
struct Solid {
    floor: f32,
    obst: Vec4,
}

impl Solid {
    #[inline]
    fn at(&self, v: IVec3) -> bool {
        if v.y as f32 + 0.5 < self.floor {
            return true;
        }
        if self.obst.w <= 0.0 {
            return false;
        }
        let o = v.as_vec3() - self.obst.truncate();
        o.length_squared() < self.obst.w * self.obst.w
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sim_step(d: &mut FluidDomain, dt: f32, time: f32, iterations: u32, tables: &Tables, force: &(dyn Fn(Vec3, Vec3) -> Vec3 + Sync)) {
    let g = Grid::new(d.dim);
    let (nx, ny) = (d.dim.x as usize, d.dim.y as usize);
    let slice = nx * ny;
    let h = d.h;
    d.origin = d.position - d.size * 0.5;
    let shift = (d.origin - d.last_origin) / h;
    d.last_origin = d.origin;
    let origin = d.origin;
    let ob = d.obstacle;
    let solid = Solid { floor: -origin.y / h, obst: Vec4::new((ob.x - origin.x) / h - 0.5, (ob.y - origin.y) / h - 0.5, (ob.z - origin.z) / h - 0.5, ob.w / h) };
    let k = dt / h;
    let voxel = |z: usize, i: usize| IVec3::new((i % nx) as i32, (i / nx) as i32, z as i32);

    // 1. advect (RK2 backtrace) in the moving frame: v, s -> tv, ts
    {
        let (v, s) = (&d.v, &d.s);
        par_slices2(&mut d.tv, &mut d.ts, slice, |z, ov, os| {
            for i in 0..ov.len() {
                let p = voxel(z, i).as_vec3() + 0.5 + shift;
                let u1 = g.sample_open(v, p).truncate();
                let u2 = g.sample_open(v, p - 0.5 * k * u1).truncate();
                let q = p - k * u2;
                ov[i] = g.sample_open(v, q).to_array();
                os[i] = g.sample_open(s, q).to_array();
            }
        });
    }
    // 2. MacCormack correction, clamped to the old field's extremes: -> v2, s2
    {
        let (v, s, tv, ts) = (&d.v, &d.s, &d.tv, &d.ts);
        par_slices2(&mut d.v2, &mut d.s2, slice, |z, ov, os| {
            for i in 0..ov.len() {
                let vx = voxel(z, i);
                let idx = z * slice + i;
                let vf = Vec4::from_array(tv[idx]);
                let sf = Vec4::from_array(ts[idx]);
                let c = vx.as_vec3() + 0.5;
                let r = c + k * vf.truncate();
                let vb = g.sample(tv, r);
                let sb = g.sample(ts, r);
                let v0 = g.sample_open(v, c + shift);
                let s0 = g.sample_open(s, c + shift);
                let vn = vf + 0.5 * (v0 - vb);
                let sn = sf + 0.5 * (s0 - sb);
                let i0 = (c + shift - k * vf.truncate() - 0.5).floor().as_ivec3();
                let (mut vlo, mut vhi, mut slo, mut shi) = (Vec4::splat(1e4), Vec4::splat(-1e4), Vec4::splat(1e4), Vec4::splat(-1e4));
                for n in 0..8 {
                    let o = i0 + IVec3::new(n & 1, (n >> 1) & 1, n >> 2);
                    let (a, b) = if g.outside(o) { (Vec4::ZERO, Vec4::ZERO) } else { (g.fetch(v, o), g.fetch(s, o)) };
                    vlo = vlo.min(a);
                    vhi = vhi.max(a);
                    slo = slo.min(b);
                    shi = shi.max(b);
                }
                ov[i] = vn.clamp(vlo, vhi).to_array();
                os[i] = sn.clamp(slo, shi).to_array();
            }
        });
    }
    // 3. vorticity
    {
        let v2 = &d.v2;
        let inv = 0.5 / h;
        par_slices(&mut d.curl, slice, |z, oc| {
            for (i, cell) in oc.iter_mut().enumerate() {
                let vx = voxel(z, i);
                let at = |o: IVec3| g.fetch(v2, vx + o).truncate();
                let (l, r) = (at(IVec3::NEG_X), at(IVec3::X));
                let (dn, up) = (at(IVec3::NEG_Y), at(IVec3::Y));
                let (b, f) = (at(IVec3::NEG_Z), at(IVec3::Z));
                let w = Vec3::new((up.z - dn.z) - (f.y - b.y), (f.x - b.x) - (r.z - l.z), (r.y - l.y) - (up.x - dn.x)) * inv;
                *cell = w.extend(w.length()).to_array();
            }
        });
    }
    // 4. sources, combustion, cooling, buoyancy, confinement, turbulence, forces: -> v, s
    {
        let (v2, s2, curl) = (&d.v2, &d.s2, &d.curl);
        let src = &d.sources;
        let p = (d.ignition, d.burn_rate, d.heat_per_fuel, d.soot_yield, d.cooling, d.radiative, d.soot_decay, d.fuel_decay, d.buoyancy, d.soot_weight, d.vorticity, d.expansion);
        let (ignition, burn_rate, heat_per_fuel, soot_yield, cooling, radiative, soot_decay, fuel_decay, buoyancy, soot_weight, vorticity, expansion) = p;
        let (coupling, damping, turbulence, turb_freq, soot_erode, soot_cool) = (d.force_coupling, d.damping, d.turbulence, d.turbulence_freq, d.soot_erode, d.soot_cool);
        par_slices2(&mut d.v, &mut d.s, slice, |z, ov, os| {
            for i in 0..ov.len() {
                let vx = voxel(z, i);
                if solid.at(vx) {
                    ov[i] = [0.0; 4];
                    os[i] = [0.0; 4];
                    continue;
                }
                let idx = z * slice + i;
                let mut vel = Vec4::from_array(v2[idx]).truncate();
                let mut s = Vec4::from_array(s2[idx]);
                let pw = origin + (vx.as_vec3() + 0.5) * h;
                for e in src {
                    let dd = pw - e.pos;
                    let r = dd.length();
                    if r >= e.radius {
                        continue;
                    }
                    let mut w = 1.0 - smoothstep(0.3 * e.radius, e.radius, r);
                    if e.noise > 0.0 {
                        // A lumpy, flickering source: the noise scrolls up through it.
                        let np = pw * e.noise_scale + Vec3::new(e.seed, e.seed * 0.37 - time * 0.8 * e.noise_scale, e.seed * 0.71);
                        w *= 1.0 + (smoothstep(0.3, 0.7, tables.noise3(np * 0.25)) - 1.0) * e.noise;
                    }
                    if w <= 0.0 {
                        continue;
                    }
                    let out = if r > 1e-4 { dd / r } else { Vec3::ZERO };
                    let target = e.vel + out * e.radial;
                    vel = vel.lerp(target, w * (1.0 - (-e.coupling * dt).exp()));
                    let add = Vec3::new(e.temp, e.fuel, e.soot) * w;
                    if e.burst {
                        let m = s.truncate().max(add);
                        s = m.extend(s.w);
                    } else {
                        s += (add * dt).extend(0.0);
                    }
                }
                let (mut th, mut fuel, mut soot) = (s.x.max(0.0), s.y.max(0.0), s.z.max(0.0));
                let burn = fuel * (1.0 - (-burn_rate * dt).exp()) * smoothstep(0.5 * ignition, ignition, th);
                fuel -= burn;
                th += burn * heat_per_fuel;
                soot += burn * soot_yield;
                let expand = burn / dt.max(1e-4) * expansion;
                th *= (-cooling * dt).exp();
                th /= (1.0 + 3.0 * radiative * dt * th * th * th * (1.0 + soot_cool * soot)).powf(1.0 / 3.0);
                soot = (soot * (-soot_decay * dt).exp() - soot_erode * dt).max(0.0);
                fuel *= (-fuel_decay * dt).exp();
                let mut acc = Vec3::new(0.0, buoyancy * th - soot_weight * soot, 0.0);
                let c = g.fetch(curl, vx);
                let mag = |o: IVec3| g.fetch(curl, vx + o).w;
                let eta = Vec3::new(mag(IVec3::X) - mag(IVec3::NEG_X), mag(IVec3::Y) - mag(IVec3::NEG_Y), mag(IVec3::Z) - mag(IVec3::NEG_Z));
                let el = eta.length();
                if el > 1e-4 {
                    acc += vorticity * h * (eta / el).cross(c.truncate());
                }
                if turbulence > 0.0 {
                    acc += tables.curl3(pw * turb_freq + Vec3::new(0.0, -time * 0.6 * turb_freq, 0.0)) * (turbulence * th.min(1.0));
                }
                if coupling != 0.0 {
                    acc += force(pw, vel) * coupling;
                }
                vel = (vel + acc * dt) * (-damping * dt).exp();
                ov[i] = vel.clamp(Vec3::splat(-60.0), Vec3::splat(60.0)).extend(0.0).to_array();
                os[i] = [th.min(4.0), fuel.min(4.0), soot.min(8.0), expand];
            }
        });
    }
    // 5. divergence minus expansion, and the warm-started pressure
    {
        let (v, s) = (&d.v, &d.s);
        let inv = 0.5 / h;
        par_slices2(&mut d.rhs, &mut d.p, slice, |z, ob, op| {
            for i in 0..ob.len() {
                let vx = voxel(z, i);
                if solid.at(vx) {
                    ob[i] = 0.0;
                    op[i] = 0.0;
                    continue;
                }
                let at = |o: IVec3| if solid.at(vx + o) { Vec3::ZERO } else { g.fetch(v, vx + o).truncate() };
                let div = (at(IVec3::X).x - at(IVec3::NEG_X).x + at(IVec3::Y).y - at(IVec3::NEG_Y).y + at(IVec3::Z).z - at(IVec3::NEG_Z).z) * inv;
                ob[i] = h * h * (div - s[z * slice + i][3]);
                op[i] *= 0.9;
            }
        });
    }
    // 6. Jacobi: open air (0) outside, Neumann at solids
    for _ in 0..iterations {
        {
            let (p, rhs) = (&d.p, &d.rhs);
            par_slices(&mut d.p2, slice, |z, out| {
                for i in 0..out.len() {
                    let vx = voxel(z, i);
                    if solid.at(vx) {
                        out[i] = 0.0;
                        continue;
                    }
                    let pc = p[z * slice + i];
                    let pn = |o: IVec3| {
                        let n = vx + o;
                        if solid.at(n) {
                            pc
                        } else if g.outside(n) {
                            0.0
                        } else {
                            p[g.index(n.x, n.y, n.z)]
                        }
                    };
                    let sum = pn(IVec3::X) + pn(IVec3::NEG_X) + pn(IVec3::Y) + pn(IVec3::NEG_Y) + pn(IVec3::Z) + pn(IVec3::NEG_Z);
                    out[i] = (sum - rhs[z * slice + i]) / 6.0;
                }
            });
        }
        std::mem::swap(&mut d.p, &mut d.p2);
    }
    // 7. project: subtract the pressure gradient; no flow into the floor: v, s, p -> v2, s2
    {
        let (v, s, p) = (&d.v, &d.s, &d.p);
        let inv = 0.5 / h;
        par_slices2(&mut d.v2, &mut d.s2, slice, |z, ov, os| {
            for i in 0..ov.len() {
                let vx = voxel(z, i);
                if solid.at(vx) {
                    ov[i] = [0.0; 4];
                    os[i] = [0.0; 4];
                    continue;
                }
                let idx = z * slice + i;
                let pc = p[idx];
                let pn = |o: IVec3| {
                    let n = vx + o;
                    if solid.at(n) {
                        pc
                    } else if g.outside(n) {
                        0.0
                    } else {
                        p[g.index(n.x, n.y, n.z)]
                    }
                };
                let grad = Vec3::new(pn(IVec3::X) - pn(IVec3::NEG_X), pn(IVec3::Y) - pn(IVec3::NEG_Y), pn(IVec3::Z) - pn(IVec3::NEG_Z)) * inv;
                let mut vel = Vec4::from_array(v[idx]).truncate() - grad;
                if solid.at(vx + IVec3::NEG_Y) {
                    vel.y = vel.y.max(0.0);
                }
                ov[i] = vel.extend(0.0).to_array();
                let sc = s[idx];
                os[i] = [sc[0], sc[1], sc[2], 0.0];
            }
        });
    }
    std::mem::swap(&mut d.v, &mut d.v2);
    std::mem::swap(&mut d.s, &mut d.s2);

    // The CPU heat mirror: pending fuel burns at the sim's rate, heat cools at its rate.
    let burned = d.fuel_pool * (1.0 - (-d.burn_rate * dt).exp());
    d.fuel_pool -= burned;
    d.heat = (d.heat + burned * d.heat_per_fuel) * (-(d.cooling + 0.6 * d.radiative) * dt).exp();
}

/// The look's transfer functions (shared with the shader's).
#[derive(Clone, Copy)]
struct Look {
    look0: Vec4,
    look1: Vec4,
}

impl Look {
    fn of(d: &FluidDomain) -> Self {
        Look { look0: Vec4::new(d.emission, d.soot_density, d.flame_density, d.absorb), look1: Vec4::new(d.temperature, 300.0, d.fuel_density, d.chroma) }
    }
    fn kelvin(&self, th: f32) -> f32 {
        self.look1.y + (self.look1.x - self.look1.y) * th
    }
    fn flame(&self, th: f32) -> f32 {
        smoothstep(0.12, 0.5, th)
    }
    fn glow(&self, th: f32) -> f32 {
        let t = self.kelvin(th);
        let k = (12000.0 / self.look1.x - 12000.0 / t.max(400.0)).exp();
        k / (1.0 + 0.08 * k) * smoothstep(0.08, 0.25, th)
    }
    fn sigma_hot(&self, s: Vec4) -> f32 {
        self.look0.y * s.z.max(0.0) + self.look0.z * self.flame(s.x)
    }
    fn sigma(&self, s: Vec4) -> f32 {
        self.sigma_hot(s) * (1.0 + 6.0 * self.look0.w * self.flame(s.x)) + self.look1.z * s.y.max(0.0)
    }
}

/// The half-resolution light volume (step 8): sun and sky optical depth, occupancy (with the
/// vorticity, for the sub-grid detail) and the fire's own light.
fn light_pass(d: &mut FluidDomain, sun_dir: Vec3) {
    let g = Grid::new(d.dim);
    let look = Look::of(d);
    let h = d.h;
    let (cx, cy) = (d.cdim.x as usize, d.cdim.y as usize);
    let slice = cx * cy;
    let fire = look.look0.x * (1.0 - look.look0.w) * d.fire_light / 27.0;
    let empty = d.empty_below.max(1e-3);
    let (s, curl) = (&d.s, &d.curl);
    let dim = g.dim;
    let in_box = |q: Vec3| q.cmpge(Vec3::ZERO).all() && q.cmple(dim).all();
    par_slices(&mut d.light, slice, |z, out| {
        for (i, cell) in out.iter_mut().enumerate() {
            let c = IVec3::new((i % cx) as i32, (i / cx) as i32, z as i32);
            let p = (c.as_vec3() + 0.5) * 2.0;
            let (mut pw, mut occ) = (0.0f32, 0.0f32);
            for kk in 0..27 {
                let o = Vec3::new((kk % 3) as f32, ((kk / 3) % 3) as f32, (kk / 9) as f32) - 1.0;
                let st = g.sample(s, p + o * 2.0);
                let th = st.x.max(0.0);
                occ = occ.max(look.sigma(st) + th + st.y.max(0.0));
                pw += look.glow(th) * look.sigma_hot(st).min(4.0) / (1.0 + o.dot(o));
            }
            let (mut tau, mut tau_up) = (0.0, 0.0);
            if occ <= empty {
                occ = 0.0;
            }
            if occ > 0.0 {
                let step = 2.5;
                let mut q = p + sun_dir * (0.5 * step);
                for _ in 0..48 {
                    if !in_box(q) {
                        break;
                    }
                    tau += look.sigma(g.sample(s, q));
                    q += sun_dir * step;
                }
                tau *= step * h;
                let mut q = p + Vec3::Y * 2.0;
                for _ in 0..10 {
                    if q.y > dim.y {
                        break;
                    }
                    tau_up += look.sigma(g.sample(s, q)) * 4.0 * h;
                    q.y += 4.0;
                }
            }
            let vort = g.sample(curl, p).w;
            *cell = [tau, tau_up, if occ > 0.0 { 1.0 + vort } else { 0.0 }, pw * fire];
        }
    });
}

/// f32 to IEEE half (round to nearest even), for the 16-bit float textures.
pub fn f16_bits(x: f32) -> u16 {
    let b = x.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 255 {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (man | 0x80_0000) >> (1 - e);
        let round = (m >> 12) & 1;
        return sign | ((m >> 13) + round) as u16;
    }
    let half = sign as u32 | ((e as u32) << 10) | (man >> 13);
    let rest = man & 0x1fff;
    let up = rest > 0x1000 || (rest == 0x1000 && (half & 1) == 1);
    (half + up as u32) as u16
}

/// Writes a grid into its atlas (RGBA16F, slices tiled), only the tiles it uses.
fn fill_atlas(bytes: &mut Vec<u8>, atlas: UVec2, n: UVec3, tiles: UVec2, grid: &[V4], keep: [bool; 4]) {
    let w = atlas.x as usize;
    bytes.resize(w * atlas.y as usize * 8, 0);
    let (nx, ny, nz) = (n.x as usize, n.y as usize, n.z as usize);
    for z in 0..nz {
        let (tx, ty) = (z % tiles.x as usize, z / tiles.x as usize);
        for y in 0..ny {
            let row = (ty * ny + y) * w + tx * nx;
            for x in 0..nx {
                let v = grid[(z * ny + y) * nx + x];
                let o = (row + x) * 8;
                for c in 0..4 {
                    let h = if keep[c] { f16_bits(v[c]) } else { 0 };
                    bytes[o + c * 2..o + c * 2 + 2].copy_from_slice(&h.to_le_bytes());
                }
            }
        }
    }
}

fn atlas_image(size: UVec2) -> Image {
    let mut image = Image::new(Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 }, TextureDimension::D2, vec![0; (size.x * size.y * 8) as usize], TextureFormat::Rgba16Float, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor { mag_filter: ImageFilterMode::Linear, min_filter: ImageFilterMode::Linear, ..default() });
    image
}

pub(super) fn plugin(app: &mut App) {
    bevy::asset::embedded_asset!(app, "fluid.wesl");
    app.init_resource::<FluidVolumes>()
        .add_systems(Update, simulate_fluids.in_set(super::VfxSystems::Simulate))
        .add_systems(Update, draw_fluids.in_set(super::VfxSystems::Draw));
}

/// Steps every domain by the game's time (paused and stepped like the rest).
fn simulate_fluids(time: Res<Time>, mut fluids: ResMut<FluidVolumes>, pool: Res<super::ParticlePool>, suns: Query<(&DirectionalLight, &GlobalTransform)>) {
    if !fluids.any_active() {
        return;
    }
    let (sun_dir, _) = super::render::sun(&suns);
    let force = |p: Vec3, v: Vec3| {
        let mut kill = false;
        pool.force_accel(p, v, &mut kill)
    };
    let now = time.elapsed_secs_wrapped() % 3600.0;
    fluids.step(time.delta_secs(), now, sun_dir.truncate().normalize_or(Vec3::Y), &force);
}

/// Passes each domain's grids and look to its raymarching shape.
fn draw_fluids(
    mut fluids: ResMut<FluidVolumes>,
    mut shapes: ResMut<FxShapes>,
    mut images: ResMut<Assets<Image>>,
    cameras: Query<(&Camera, &Projection, &GlobalTransform), With<Camera3d>>,
) {
    let (cam_pos, m_per_px) = cameras
        .iter()
        .find(|(c, _, _)| c.is_active)
        .map(|(c, p, t)| {
            let height = c.physical_viewport_size().map_or(720.0, |s| s.y as f32);
            let fov = match p {
                Projection::Perspective(p) => p.fov,
                _ => 0.8,
            };
            // The original marches in a half-resolution pass.
            (t.translation(), 2.0 * (fov * 0.5).tan() / (0.5 * height))
        })
        .unwrap_or((Vec3::new(0.0, 5.0, 10.0), 0.002));
    let FluidVolumes { domains, atlas, bytes, light_bytes, step_voxels, max_steps, .. } = &mut *fluids;
    for d in domains.iter_mut() {
        let Some(id) = d.shape else {
            if !d.active {
                continue;
            }
            let (a, b) = (images.add(atlas_image(atlas.0)), images.add(atlas_image(atlas.1)));
            let mut desc = ShapeDesc::new("Fluid volume", Cuboid::new(1.0, 1.0, 1.0).into(), SHADER, FxBlend::Premultiplied);
            desc.texture = Some(a.clone());
            desc.texture2 = Some(b.clone());
            // As the original: back faces with no depth test (one fragment per pixel, the camera
            // inside the box or not), rays cut by the scene's depth instead (Corrosion Cloud's 15 m
            // layer has the camera in it; depth-tested, its back faces under the floor hid it).
            desc.inside = true;
            desc.reads_depth = true;
            d.shape = Some(shapes.add(desc));
            d.images = Some((a, b));
            continue;
        };
        let shape = shapes.get_mut(id);
        shape.visible = d.active && d.visible;
        if !shape.visible {
            continue;
        }
        let Some((a, b)) = d.images.clone() else { continue };
        fill_atlas(bytes, atlas.0, d.dim, d.tiles, &d.s, [true, true, true, false]);
        fill_atlas(light_bytes, atlas.1, d.cdim, d.ctiles, &d.light, [true; 4]);
        if let Some(mut img) = images.get_mut(&a) {
            img.data = Some(bytes.clone());
        }
        if let Some(mut img) = images.get_mut(&b) {
            img.data = Some(light_bytes.clone());
        }
        let h = d.h;
        let steps = (*max_steps).max(8) as f32;
        let dist = (cam_pos - d.position).length();
        let dtm = (*step_voxels * d.step_scale * h).max(dist * m_per_px).max(d.size.length() / steps);
        let inv_atlas = |s: UVec2| Vec2::new(1.0 / s.x as f32, 1.0 / s.y as f32);
        let (ia, ib) = (inv_atlas(atlas.0), inv_atlas(atlas.1));
        let p = &mut shape.params;
        p[0] = d.origin.extend(h);
        p[1] = d.dim.as_vec3().extend(0.0);
        p[2] = Vec4::new(d.tiles.x as f32, d.tiles.y as f32, ia.x, ia.y);
        p[3] = d.cdim.as_vec3().extend(0.0);
        p[4] = Vec4::new(d.ctiles.x as f32, d.ctiles.y as f32, ib.x, ib.y);
        p[5] = Vec4::new(dtm, steps, d.upres, (1.0 / (4.0 * d.upres_scale * h)).min(1.0 / (16.0 * dtm)));
        p[6] = Vec4::new(d.edge_fade, m_per_px, if d.origin.y > -0.5 * h { 1.0 } else { 0.0 }, 1.0 / d.near_fade.max(0.01));
        p[7] = Vec4::new(d.g, d.sun, d.sky, 1.0);
        p[8] = d.soot_color.extend(0.0);
        p[9] = Vec4::new(d.detail_erode, d.detail_freq.min(1.0 / (12.0 * dtm)), d.detail_heat, (3.0 * h / dtm).floor().max(1.0));
        p[10] = d.detail_center.extend(0.0);
        let look = Look::of(d);
        p[11] = look.look0;
        p[12] = look.look1;
        p[13] = d.tint.extend(0.0);
        shape.transform = Transform::from_translation(d.origin + d.size * 0.5).with_scale(d.size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(d: &FluidDomain, c: usize) -> f32 {
        d.s.iter().map(|s| s[c]).sum()
    }

    fn centroid_y(d: &FluidDomain) -> f32 {
        let (nx, ny) = (d.dim.x as usize, d.dim.y as usize);
        let (mut m, mut y) = (0.0, 0.0);
        for (i, s) in d.s.iter().enumerate() {
            m += s[0];
            y += s[0] * ((i / nx) % ny) as f32;
        }
        y / m.max(1e-6)
    }

    fn quiet(d: &mut FluidDomain) {
        d.cooling = 0.0;
        d.radiative = 0.0;
        d.soot_decay = 0.0;
        d.fuel_decay = 0.0;
        d.burn_rate = 0.0;
        d.vorticity = 0.0;
        d.damping = 0.0;
        d.force_coupling = 0.0;
    }

    #[test]
    fn hot_gas_rises_and_soot_is_kept_by_advection() {
        let mut f = FluidVolumes::new(24, 1);
        let id = f.acquire(FluidAcquire { size: Vec3::splat(4.0), position: Some(Vec3::new(0.0, 2.2, 0.0)), ..default() }).unwrap();
        quiet(f.get_mut(id));
        f.get_mut(id).buoyancy = 5.0;
        f.get_mut(id).emit(&FluidSource { pos: Vec3::new(0.0, 1.0, 0.0), radius: 0.8, temp: 1.0, soot: 1.0, burst: true, ..default() });
        let none = |_: Vec3, _: Vec3| Vec3::ZERO;
        f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
        let (soot0, y0) = (total(f.get(id), 2), centroid_y(f.get(id)));
        assert!(soot0 > 1.0, "the source filled soot: {soot0}");
        for _ in 0..30 {
            f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
        }
        let (soot1, y1) = (total(f.get(id), 2), centroid_y(f.get(id)));
        assert!(y1 > y0 + 0.5, "heat rose: {y0} -> {y1}");
        assert!((soot1 / soot0 - 1.0).abs() < 0.15, "soot kept by advection: {soot0} -> {soot1}");
    }

    #[test]
    fn heat_cools_and_fuel_burns_into_heat_and_soot() {
        let mut f = FluidVolumes::new(16, 1);
        let id = f.acquire(FluidAcquire { size: Vec3::splat(3.0), position: Some(Vec3::new(0.0, 1.6, 0.0)), ..default() }).unwrap();
        f.get_mut(id).buoyancy = 0.0;
        f.get_mut(id).emit(&FluidSource { pos: Vec3::new(0.0, 1.5, 0.0), radius: 0.8, fuel: 2.0, temp: 1.0, burst: true, ..default() });
        let none = |_: Vec3, _: Vec3| Vec3::ZERO;
        f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
        let fuel0 = total(f.get(id), 1);
        // (Expansion pushes the gas out at first, and semi-Lagrangian advection doesn't conserve a
        // divergent field: the totals swell before burning brings them down, as in the original.)
        for _ in 0..40 {
            f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
        }
        assert!(total(f.get(id), 1) < 0.8 * fuel0, "fuel burned: {fuel0} -> {}", total(f.get(id), 1));
        assert!(total(f.get(id), 2) > 0.1, "into soot");
        assert!(f.get(id).heat() > 0.0);
        let th = total(f.get(id), 0);
        for _ in 0..120 {
            f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
        }
        assert!(total(f.get(id), 0) < 0.6 * th, "heat cooled");
        let l = &f.get(id).light;
        assert!(l.iter().any(|t| t[2] > 0.0), "the light volume sees the gas");
    }

    #[test]
    fn the_pool_hands_out_its_slots_and_takes_them_back() {
        let mut f = FluidVolumes::new(16, 2);
        let a = f.acquire(FluidAcquire::default()).unwrap();
        let b = f.acquire(FluidAcquire::default()).unwrap();
        assert!(f.acquire(FluidAcquire::default()).is_none());
        f.release(a);
        assert_eq!(f.acquire(FluidAcquire { size: Vec3::new(4.2, 9.0, 4.2), ..default() }), Some(a));
        let d = f.get(a);
        assert!(d.dim().y > d.dim().x, "elongated: {:?}", d.dim());
        assert_ne!(a, b);
    }

    #[test]
    fn half_floats_round_trip() {
        for (x, bits) in [(0.0f32, 0u16), (1.0, 0x3c00), (-2.0, 0xc000), (0.5, 0x3800), (65504.0, 0x7bff), (1e6, 0x7c00)] {
            assert_eq!(f16_bits(x), bits, "{x}");
        }
    }

    /// The sim's cost per frame (run with `--release -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn sim_cost_per_frame() {
        for res in [32, 40, 48] {
            let mut f = FluidVolumes::new(res, 1);
            let id = f.acquire(FluidAcquire { size: Vec3::new(8.5, 10.0, 8.5), position: Some(Vec3::new(0.0, 4.9, 0.0)), ..default() }).unwrap();
            let none = |_: Vec3, _: Vec3| Vec3::ZERO;
            f.get_mut(id).emit(&FluidSource { pos: Vec3::new(0.0, 1.5, 0.0), radius: 1.3, fuel: 2.0, temp: 1.05, burst: true, radial: 7.0, coupling: 400.0, noise: 0.85, noise_scale: 2.2, ..default() });
            f.step(1.0 / 60.0, 0.0, Vec3::Y, &none);
            let start = std::time::Instant::now();
            for _ in 0..30 {
                f.step(1.0 / 60.0, 0.0, Vec3::new(0.3, 0.9, 0.2).normalize(), &none);
            }
            eprintln!("res {res} ({:?} voxels): {:?} a frame", f.get(id).dim(), start.elapsed() / 30);
        }
    }
}
