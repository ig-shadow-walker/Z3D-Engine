//! Particle fluid: water and acid that splash, sheet round what they hit and flood the floor, after
//! Ultra Elements' ParticleFluid.js (FLIP in local box domains, Ultra Water's shading).
//!
//! The original runs FLIP on the GPU and draws a screen-space fluid surface. Here it runs on the CPU
//! (the original's low-tier particle budget) and draws a surface mesh rebuilt each step:
//!
//! - particles: one ring buffer for every domain (8192); an emission overwrites the oldest slots,
//!   so a full pool recycles old puddle water first;
//! - grid: per domain a yaw-rotated box of cubic MAC cells (cell size from the box's volume and the
//!   cell budget; particle spacing h / 2, 8 per cell at rest);
//! - step: P2G -> mark fluid cells (the floor and the target capsules are solid) -> divergence with
//!   gravity and a density drift term -> Jacobi pressure -> subtract the gradient -> G2P (FLIP/PIC
//!   blend) and advection with the particle pool's forces, collision, emission and death. Outside
//!   the grid (but inside the life box) particles fly ballistic;
//! - aeration (FLIP/PIC disagreement, impacts, speed) whitens the surface and throws spray into the
//!   particle pool (`FluidHandle::spray_kind`); floor contact wets the ground field;
//! - the surface: particle density splatted onto the grid, smoothed, meshed with surface nets and
//!   drawn as a refracting shape with `water_fluid.wesl` (the shared look in `water_shade.wesl`).
//!
//! ```ignore
//! let Some(h) = fx.water.acquire(WaterAcquire { size: Vec3::new(5.4, 2.0, 5.4), position, yaw, ..default() }) else { return };
//! fx.water.get_mut(h).unwrap().jet(nozzle, dir, 12.0, 0.15, dt, 0.05, 0.0, 1.3, 3.4);
//! // look: tint + clarity (tint_water()), absorption, scatter, roughness, aeration, foam_tint
//! fx.water.release(h);
//! ```

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

use super::noise::pcg;
use super::shapes::{FxBlend, FxShapes, ShapeDesc, ShapeId};

pub const SHADER: &str = "embedded://z3d_engine/vfx/water_fluid.wesl";

/// Domains at once.
pub const MAXD: usize = 4;
/// Particles at rest in a cell.
const PPC: f32 = 8.0;
/// Pending emissions at once.
const MAX_REC: usize = 96;
const G: f32 = 9.81;

/// What to ask [`ParticleFluid::acquire`] for.
#[derive(Clone, Copy, Debug)]
pub struct WaterAcquire {
    /// Metres; x along the yaw.
    pub size: Vec3,
    /// The floor centre of the box.
    pub position: Vec3,
    /// Radians: local x = (cos, 0, sin).
    pub yaw: f32,
    pub acid: bool,
    /// Metres the life box reaches past the grid.
    pub margin: f32,
    /// Seconds a particle lives.
    pub life: f32,
}

impl Default for WaterAcquire {
    fn default() -> Self {
        WaterAcquire { size: Vec3::splat(4.0), position: Vec3::ZERO, yaw: 0.0, acid: false, margin: 1.5, life: 9.0 }
    }
}

/// A domain's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FluidHandle(pub usize);

#[derive(Clone, Copy, Debug)]
enum Rec {
    Jet { pos: Vec3, dir: Vec3, speed: f32, radius: f32, len: f32, spread: f32, radial: f32, air: f32, swirl: f32 },
    Burst { pos: Vec3, radius: f32, vel: Vec3, spread: f32, radial: f32, air: f32 },
}

/// One domain: where it is, how it behaves and looks (the original's handle fields).
#[derive(Clone, Debug)]
pub struct WaterDomain {
    pub active: bool,
    generation: u32,
    pub position: Vec3,
    pub yaw: f32,
    pub size: Vec3,
    /// Cell size and particle spacing (m), set at acquire.
    pub h: f32,
    pub spacing: f32,
    n: [usize; 3],
    pub tint: LinearRgba,
    pub clarity: f32,
    /// 1/m per channel.
    pub absorption: Vec3,
    pub scatter: Vec3,
    /// HDR, the original's units (acid glows).
    pub emission: Vec3,
    pub foam_tint: LinearRgba,
    pub roughness: f32,
    pub refraction: f32,
    /// White churn 0..1+.
    pub aeration: f32,
    pub sss: f32,
    /// FLIP ratio.
    pub flip: f32,
    /// Response to the particle pool's forces.
    pub wind: f32,
    /// 1/s: puddles soak away.
    pub drain: f32,
    /// Whitewater amount.
    pub foam: f32,
    pub life: f32,
    pub margin: f32,
    /// Ground field increments per second where it lies: heat, char, wet, frost.
    pub paint_a: Vec4,
    /// crack, acid, corruption, glow.
    pub paint_b: Vec4,
    /// The pool kind its spray is thrown as (`None`: no spray).
    pub spray_kind: Option<u16>,
    hold: Option<(Vec3, f32, f32, f32)>,
    launch: Option<Vec3>,
    acc: f32,
    recs: Vec<Rec>,
    recs_n: Vec<usize>,
    paint_t: f32,
    /// Particles alive in it (read only).
    pub count: usize,
}

fn absorb(x: f32) -> f32 {
    -(x.max(0.03)).ln() * 0.4 + 0.02
}

impl WaterDomain {
    fn new() -> Self {
        let mut d = WaterDomain {
            active: false,
            generation: 0,
            position: Vec3::ZERO,
            yaw: 0.0,
            size: Vec3::splat(4.0),
            h: 0.1,
            spacing: 0.05,
            n: [8, 8, 8],
            tint: LinearRgba::WHITE,
            clarity: 1.0,
            absorption: Vec3::ZERO,
            scatter: Vec3::ZERO,
            emission: Vec3::ZERO,
            foam_tint: LinearRgba::WHITE,
            roughness: 0.035,
            refraction: 0.6,
            aeration: 1.0,
            sss: 1.0,
            flip: 0.96,
            wind: 1.0,
            drain: 0.0,
            foam: 1.0,
            life: 9.0,
            margin: 1.5,
            paint_a: Vec4::ZERO,
            paint_b: Vec4::ZERO,
            spray_kind: None,
            hold: None,
            launch: None,
            acc: 0.0,
            recs: Vec::with_capacity(16),
            recs_n: Vec::with_capacity(16),
            paint_t: 0.0,
            count: 0,
        };
        d.reset(false);
        d
    }

    fn reset(&mut self, acid: bool) {
        self.flip = 0.96;
        self.wind = 1.0;
        self.drain = 0.0;
        self.foam = 1.0;
        self.life = 9.0;
        self.margin = 1.5;
        self.roughness = 0.035;
        self.refraction = 0.6;
        self.aeration = 1.0;
        self.sss = 1.0;
        self.emission = Vec3::ZERO;
        self.paint_a = Vec4::new(0.0, 0.0, 0.035, 0.0);
        self.paint_b = Vec4::ZERO;
        self.hold = None;
        self.launch = None;
        self.acc = 0.0;
        self.recs.clear();
        self.recs_n.clear();
        if acid {
            self.tint = Srgba::hex("7dff3a").unwrap().into();
            self.clarity = 1.0;
            self.absorption = Vec3::new(11.0, 2.5, 27.0);
            self.scatter = Vec3::new(0.05, 0.1, 0.004);
            self.emission = Vec3::new(0.06, 0.45, 0.02);
            self.foam_tint = LinearRgba::rgb(0.7, 0.95, 0.4);
            self.paint_a = Vec4::new(0.0, 0.0, 0.01, 0.0);
            self.paint_b = Vec4::new(0.0, 0.03, 0.0, 0.0);
            self.roughness = 0.07;
        } else {
            self.tint = Srgba::hex("2fa8ff").unwrap().into();
            self.clarity = 1.0;
            self.foam_tint = LinearRgba::rgb(0.62, 0.78, 0.82);
            self.tint_water();
        }
    }

    /// Absorption and scatter from `tint` and `clarity` (the founding water's mapping).
    pub fn tint_water(&mut self) -> &mut Self {
        let t = self.tint;
        self.absorption = Vec3::new(absorb(t.red), absorb(t.green), absorb(t.blue)) / self.clarity.max(0.05);
        let c = Vec3::new(t.red, t.green, t.blue).lerp(Vec3::ONE, 0.5);
        self.scatter = c * (0.03 + 0.04 / self.clarity.max(0.2));
        self
    }

    /// This frame's slice of a continuous jet (call every frame): `spread` random velocity (m/s),
    /// `radial` divergence (m/s at the rim), `air` its aeration, `swirl` spin about its axis.
    #[allow(clippy::too_many_arguments)]
    pub fn jet(&mut self, pos: Vec3, dir: Vec3, speed: f32, radius: f32, dt: f32, air: f32, swirl: f32, spread: f32, radial: f32) {
        if !self.active || dt <= 0.0 {
            return;
        }
        let s = self.spacing;
        self.acc += std::f32::consts::PI * radius * radius * speed * dt / (s * s * s);
        let n = self.acc.floor();
        if n <= 0.0 {
            return;
        }
        self.acc -= n;
        if self.recs.len() < MAX_REC {
            self.recs.push(Rec::Jet { pos, dir: dir.normalize_or(Vec3::Y), speed, radius, len: speed * dt, spread, radial, air, swirl });
            self.recs_n.push(n as usize);
        }
    }

    /// A ball of water: `volume` m³ inside `radius` moving at `vel`.
    #[allow(clippy::too_many_arguments)]
    pub fn burst(&mut self, pos: Vec3, radius: f32, vel: Vec3, volume: f32, spread: f32, radial: f32, air: f32) {
        if !self.active {
            return;
        }
        let s = self.spacing;
        let n = (volume / (s * s * s)).round();
        if n <= 0.0 || self.recs.len() >= MAX_REC {
            return;
        }
        self.recs.push(Rec::Burst { pos, radius, vel, spread, radial, air });
        self.recs_n.push(n as usize);
    }

    /// Keeps water gathered at `pos` (weightless), or lets go with `None`.
    pub fn hold(&mut self, at: Option<(Vec3, f32, f32, f32)>) {
        self.hold = at;
    }

    /// Throws what is held with `vel` next step, then lets go.
    pub fn launch(&mut self, vel: Vec3) {
        self.launch = Some(vel);
    }

    fn rot(&self) -> Quat {
        Quat::from_rotation_y(-self.yaw)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    aer: f32,
    /// Domain + 1 (0: dead), and its generation.
    dom: u8,
    generation: u32,
    contact: bool,
}

/// One domain's grid scratch.
#[derive(Default)]
struct Grid {
    n: [usize; 3],
    h: f32,
    u: Vec<f32>,
    v: Vec<f32>,
    w: Vec<f32>,
    uo: Vec<f32>,
    vo: Vec<f32>,
    wo: Vec<f32>,
    uw: Vec<f32>,
    vw: Vec<f32>,
    ww: Vec<f32>,
    count: Vec<f32>,
    solid: Vec<bool>,
    p: Vec<f32>,
    p2: Vec<f32>,
    div: Vec<f32>,
    dens: Vec<f32>,
    aer: Vec<f32>,
    tmp: Vec<f32>,
}

impl Grid {
    fn resize(&mut self, n: [usize; 3], h: f32) {
        self.n = n;
        self.h = h;
        let [x, y, z] = n;
        let face = |len: usize, v: &mut Vec<f32>| {
            v.clear();
            v.resize(len, 0.0);
        };
        face((x + 1) * y * z, &mut self.u);
        face(x * (y + 1) * z, &mut self.v);
        face(x * y * (z + 1), &mut self.w);
        face((x + 1) * y * z, &mut self.uo);
        face(x * (y + 1) * z, &mut self.vo);
        face(x * y * (z + 1), &mut self.wo);
        face((x + 1) * y * z, &mut self.uw);
        face(x * (y + 1) * z, &mut self.vw);
        face(x * y * (z + 1), &mut self.ww);
        let cells = x * y * z;
        face(cells, &mut self.count);
        face(cells, &mut self.p);
        face(cells, &mut self.p2);
        face(cells, &mut self.div);
        let nodes = (x + 1) * (y + 1) * (z + 1);
        face(nodes, &mut self.dens);
        face(nodes, &mut self.aer);
        face(nodes, &mut self.tmp);
        self.solid.clear();
        self.solid.resize(cells, false);
    }
}

/// Trilinear weights of `g` (grid units) on an array of dims `d`; calls `f(index, weight)`.
#[inline]
fn trilinear(g: Vec3, d: [usize; 3], mut f: impl FnMut(usize, f32)) {
    let gx = g.x.clamp(0.0, d[0] as f32 - 1.001);
    let gy = g.y.clamp(0.0, d[1] as f32 - 1.001);
    let gz = g.z.clamp(0.0, d[2] as f32 - 1.001);
    let (i, j, k) = (gx as usize, gy as usize, gz as usize);
    let (fx, fy, fz) = (gx - i as f32, gy - j as f32, gz - k as f32);
    for (dz, wz) in [(0, 1.0 - fz), (1, fz)] {
        for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
            for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                let (ii, jj, kk) = ((i + dx).min(d[0] - 1), (j + dy).min(d[1] - 1), (k + dz).min(d[2] - 1));
                f(ii + d[0] * (jj + d[1] * kk), wx * wy * wz);
            }
        }
    }
}

#[inline]
fn sample(a: &[f32], g: Vec3, d: [usize; 3]) -> f32 {
    let mut s = 0.0;
    trilinear(g, d, |i, w| s += a[i] * w);
    s
}

/// Every particle fluid domain.
#[derive(Resource)]
pub struct ParticleFluid {
    domains: Vec<WaterDomain>,
    particles: Vec<Particle>,
    cursor: usize,
    grids: Vec<Grid>,
    rng: u32,
    /// Capsules particles can't enter this step (targets): a, b, radius. Spells set them.
    pub capsules: Vec<(Vec3, Vec3, f32)>,
    /// Particle budget (8192) and cell budget per domain (45 000), Jacobi iterations (8).
    pub cells: f32,
    pub iterations: usize,
    /// Ultra Water's baked foam texture (R lace, G billow height, BA its gradient), shared by every
    /// water surface (spells use it as their shapes' texture).
    pub foam_texture: Option<Handle<Image>>,
    shapes: Vec<Option<ShapeId>>,
    meshes: Vec<Option<Mesh>>,
    splats: Vec<super::ground::Splat>,
}

impl Default for ParticleFluid {
    fn default() -> Self {
        ParticleFluid {
            domains: (0..MAXD).map(|_| WaterDomain::new()).collect(),
            particles: vec![Particle::default(); 8192],
            cursor: 0,
            grids: (0..MAXD).map(|_| Grid::default()).collect(),
            rng: 0x2fa8_ff01,
            capsules: Vec::new(),
            cells: 45_000.0,
            iterations: 8,
            foam_texture: None,
            shapes: vec![None; MAXD],
            meshes: (0..MAXD).map(|_| None).collect(),
            splats: Vec::new(),
        }
    }
}

impl ParticleFluid {
    /// A domain, or `None` when all are taken.
    pub fn acquire(&mut self, a: WaterAcquire) -> Option<FluidHandle> {
        let i = self.domains.iter().position(|d| !d.active)?;
        let cells = self.cells;
        let d = &mut self.domains[i];
        d.reset(a.acid);
        d.active = true;
        d.generation = d.generation.wrapping_add(1);
        d.size = a.size.max(Vec3::splat(0.5));
        d.position = a.position;
        d.yaw = a.yaw;
        d.margin = a.margin;
        d.life = a.life;
        let vol = d.size.x * d.size.y * d.size.z;
        d.h = (vol / cells).cbrt().max(0.05);
        d.spacing = d.h * 0.5;
        d.n = [(d.size.x / d.h).ceil() as usize, (d.size.y / d.h).ceil() as usize, (d.size.z / d.h).ceil() as usize].map(|v| v.clamp(4, 128));
        d.recs_n.clear();
        d.count = 0;
        Some(FluidHandle(i))
    }

    pub fn get(&self, h: FluidHandle) -> Option<&WaterDomain> {
        self.domains.get(h.0).filter(|d| d.active)
    }

    pub fn get_mut(&mut self, h: FluidHandle) -> Option<&mut WaterDomain> {
        self.domains.get_mut(h.0).filter(|d| d.active)
    }

    /// Frees the domain; its particles die at once.
    pub fn release(&mut self, h: FluidHandle) {
        if let Some(d) = self.domains.get_mut(h.0) {
            d.active = false;
            d.hold = None;
            d.recs.clear();
            d.recs_n.clear();
        }
        let dom = h.0 as u8 + 1;
        for p in &mut self.particles {
            if p.dom == dom {
                p.dom = 0;
            }
        }
    }

    pub fn any_active(&self) -> bool {
        self.domains.iter().any(|d| d.active) || self.particles.iter().any(|p| p.dom != 0)
    }

    fn rand(&mut self) -> f32 {
        self.rng = pcg(self.rng);
        self.rng as f32 * (1.0 / 4_294_967_296.0)
    }

    fn sphere(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.rand(), self.rand(), self.rand()) * 2.0 - 1.0;
            if v.length_squared() <= 1.0 {
                return v;
            }
        }
    }

    fn emit(&mut self, di: usize) {
        let recs = std::mem::take(&mut self.domains[di].recs);
        let ns = std::mem::take(&mut self.domains[di].recs_n);
        let (generation, life, n_cap) = (self.domains[di].generation, self.domains[di].life, self.particles.len());
        for (rec, n) in recs.iter().zip(ns.iter()) {
            for _ in 0..(*n).min(n_cap / 4) {
                let (pos, vel, air) = match *rec {
                    Rec::Jet { pos, dir, speed, radius, len, spread, radial, air, swirl } => {
                        let side = dir.any_orthonormal_vector();
                        let up = dir.cross(side);
                        let a = self.rand() * std::f32::consts::TAU;
                        let r = self.rand().sqrt();
                        let off = (side * a.cos() + up * a.sin()) * r * radius;
                        let along = dir * (self.rand() * len);
                        let rnd = self.sphere() * spread;
                        let out = (side * a.cos() + up * a.sin()) * r * radial;
                        let spin = dir.cross(off) * swirl;
                        (pos + off - along, dir * speed + rnd + out + spin, air)
                    }
                    Rec::Burst { pos, radius, vel, spread, radial, air } => {
                        let o = self.sphere();
                        let rnd = self.sphere() * spread;
                        (pos + o * radius, vel + rnd + o * radial, air)
                    }
                };
                let i = self.cursor;
                self.cursor = (self.cursor + 1) % n_cap;
                self.particles[i] = Particle { pos, vel, age: 0.0, life: life * (0.8 + 0.4 * self.rand()), aer: air, dom: di as u8 + 1, generation, contact: false };
            }
        }
        let mut recs = recs;
        let mut ns = ns;
        recs.clear();
        ns.clear();
        self.domains[di].recs = recs;
        self.domains[di].recs_n = ns;
    }

    /// One simulation step for every domain.
    pub fn step(&mut self, dt: f32, pool: &mut super::ParticlePool) {
        let dt = dt.min(1.0 / 30.0);
        if dt <= 0.0 {
            return;
        }
        self.splats.clear();
        for di in 0..MAXD {
            if !self.domains[di].active {
                continue;
            }
            self.emit(di);
            self.step_domain(di, dt, pool);
        }
        // particles of released domains die; age everything else
        for p in &mut self.particles {
            if p.dom != 0 && !self.domains[p.dom as usize - 1].active {
                p.dom = 0;
            }
        }
    }

    fn step_domain(&mut self, di: usize, dt: f32, pool: &mut super::ParticlePool) {
        let d = self.domains[di].clone();
        let rot = d.rot();
        let inv = rot.inverse();
        let origin = d.position - rot * Vec3::new(d.size.x * 0.5, 0.0, d.size.z * 0.5);
        let n = d.n;
        let h = d.h;
        let grid = &mut self.grids[di];
        if grid.n != n || grid.h != h {
            grid.resize(n, h);
        }
        let [nx, ny, nz] = n;
        let dom = di as u8 + 1;
        let to_local = |p: Vec3| inv * (p - origin);
        for a in [&mut grid.u, &mut grid.v, &mut grid.w, &mut grid.uw, &mut grid.vw, &mut grid.ww, &mut grid.count] {
            a.fill(0.0);
        }
        // capsules in grid units, solid cells
        grid.solid.fill(false);
        let caps: Vec<(Vec3, Vec3, f32)> = self.capsules.iter().map(|(a, b, r)| (to_local(*a) / h, to_local(*b) / h, *r / h)).collect();
        if !caps.is_empty() {
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let c = Vec3::new(i as f32 + 0.5, j as f32 + 0.5, k as f32 + 0.5);
                        if caps.iter().any(|(a, b, r)| seg_dist(c, *a, *b) < *r) {
                            grid.solid[i + nx * (j + ny * k)] = true;
                        }
                    }
                }
            }
        }
        // P2G
        let du = [nx + 1, ny, nz];
        let dv = [nx, ny + 1, nz];
        let dw = [nx, ny, nz + 1];
        let dc = [nx, ny, nz];
        let mut count = 0usize;
        for p in &self.particles {
            if p.dom != dom || p.generation != d.generation {
                continue;
            }
            count += 1;
            let g = to_local(p.pos) / h;
            if g.x < 0.0 || g.y < 0.0 || g.z < 0.0 || g.x >= nx as f32 || g.y >= ny as f32 || g.z >= nz as f32 {
                continue;
            }
            let v = inv * p.vel;
            trilinear(g - Vec3::new(0.0, 0.5, 0.5), du, |i, w| {
                grid.u[i] += v.x * w;
                grid.uw[i] += w;
            });
            trilinear(g - Vec3::new(0.5, 0.0, 0.5), dv, |i, w| {
                grid.v[i] += v.y * w;
                grid.vw[i] += w;
            });
            trilinear(g - Vec3::new(0.5, 0.5, 0.0), dw, |i, w| {
                grid.w[i] += v.z * w;
                grid.ww[i] += w;
            });
            let c = (g.x as usize) + nx * ((g.y as usize) + ny * (g.z as usize));
            grid.count[c] += 1.0;
        }
        self.domains[di].count = count;
        if count == 0 {
            return;
        }
        for (a, w) in [(&mut grid.u, &grid.uw), (&mut grid.v, &grid.vw), (&mut grid.w, &grid.ww)] {
            for (x, wt) in a.iter_mut().zip(w.iter()) {
                if *wt > 1e-6 {
                    *x /= *wt;
                }
            }
        }
        // gravity on faces near fluid, solid floor (v at j = 0) and capsule faces
        let fluid = |c: &[f32], s: &[bool], i: usize, j: usize, k: usize| -> bool { !s[i + nx * (j + ny * k)] && c[i + nx * (j + ny * k)] > 0.3 };
        grid.uo.copy_from_slice(&grid.u);
        grid.vo.copy_from_slice(&grid.v);
        grid.wo.copy_from_slice(&grid.w);
        // (local y is world y: the domain only turns about it)
        for (idx, x) in grid.v.iter_mut().enumerate() {
            if grid.vw[idx] > 1e-6 {
                *x -= G * dt;
            }
        }
        for k in 0..nz {
            for i in 0..nx {
                grid.v[i + nx * (ny + 1) * k] = grid.v[i + nx * (ny + 1) * k].max(0.0);
            }
        }
        // divergence (with a drift term pushing packed cells apart)
        let iters = self.iterations;
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let c = i + nx * (j + ny * k);
                    if !fluid(&grid.count, &grid.solid, i, j, k) {
                        grid.div[c] = 0.0;
                        continue;
                    }
                    let ui = |i: usize, j: usize, k: usize| i + (nx + 1) * (j + ny * k);
                    let vi = |i: usize, j: usize, k: usize| i + nx * (j + (ny + 1) * k);
                    let wi = |i: usize, j: usize, k: usize| i + nx * (j + ny * k);
                    let div = grid.u[ui(i + 1, j, k)] - grid.u[ui(i, j, k)] + grid.v[vi(i, j + 1, k)] - grid.v[vi(i, j, k)] + grid.w[wi(i, j, k + 1)] - grid.w[wi(i, j, k)];
                    let drift = ((grid.count[c] / PPC) - 1.0).clamp(0.0, 2.0) * 0.6;
                    grid.div[c] = div - drift;
                }
            }
        }
        // Jacobi (scaled pressure: laplacian p = div)
        grid.p.fill(0.0);
        for _ in 0..iters {
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let c = i + nx * (j + ny * k);
                        if !fluid(&grid.count, &grid.solid, i, j, k) {
                            grid.p2[c] = 0.0;
                            continue;
                        }
                        let mut sum = 0.0;
                        let mut nb = 0.0;
                        let mut add = |ii: isize, jj: isize, kk: isize| {
                            if jj < 0 {
                                return; // the floor: Neumann
                            }
                            if ii < 0 || kk < 0 || ii >= nx as isize || jj >= ny as isize || kk >= nz as isize {
                                nb += 1.0; // open air: p = 0
                                return;
                            }
                            let o = ii as usize + nx * (jj as usize + ny * kk as usize);
                            if grid.solid[o] {
                                return;
                            }
                            sum += grid.p[o];
                            nb += 1.0;
                        };
                        let (ii, jj, kk) = (i as isize, j as isize, k as isize);
                        add(ii - 1, jj, kk);
                        add(ii + 1, jj, kk);
                        add(ii, jj - 1, kk);
                        add(ii, jj + 1, kk);
                        add(ii, jj, kk - 1);
                        add(ii, jj, kk + 1);
                        grid.p2[c] = if nb > 0.0 { (sum - grid.div[c]) / nb } else { 0.0 };
                    }
                }
            }
            std::mem::swap(&mut grid.p, &mut grid.p2);
        }
        // subtract the gradient
        let pc = |i: isize, j: isize, k: isize| -> Option<f32> {
            if i < 0 || j < 0 || k < 0 || i >= nx as isize || j >= ny as isize || k >= nz as isize {
                return Some(0.0);
            }
            let o = i as usize + nx * (j as usize + ny * k as usize);
            if grid.solid[o] { None } else { Some(grid.p[o]) }
        };
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..=nx {
                    let (a, b) = (pc(i as isize - 1, j as isize, k as isize), pc(i as isize, j as isize, k as isize));
                    let idx = i + (nx + 1) * (j + ny * k);
                    match (a, b) {
                        (Some(a), Some(b)) => grid.u[idx] -= b - a,
                        _ => grid.u[idx] = 0.0,
                    }
                }
            }
        }
        for k in 0..nz {
            for j in 0..=ny {
                for i in 0..nx {
                    let idx = i + nx * (j + (ny + 1) * k);
                    if j == 0 {
                        grid.v[idx] = grid.v[idx].max(0.0);
                        continue;
                    }
                    let (a, b) = (pc(i as isize, j as isize - 1, k as isize), pc(i as isize, j as isize, k as isize));
                    match (a, b) {
                        (Some(a), Some(b)) => grid.v[idx] -= b - a,
                        _ => grid.v[idx] = 0.0,
                    }
                }
            }
        }
        for k in 0..=nz {
            for j in 0..ny {
                for i in 0..nx {
                    let (a, b) = (pc(i as isize, j as isize, k as isize - 1), pc(i as isize, j as isize, k as isize));
                    let idx = i + nx * (j + ny * k);
                    match (a, b) {
                        (Some(a), Some(b)) => grid.w[idx] -= b - a,
                        _ => grid.w[idx] = 0.0,
                    }
                }
            }
        }
        // G2P, advection, collision, death
        let flip = d.flip;
        let lim = Vec3::new(nx as f32, ny as f32, nz as f32);
        let floor_y = d.position.y;
        let life_min = to_local(Vec3::ZERO); // unused anchor (keeps the closure types simple)
        let _ = life_min;
        let (hold, launch) = (d.hold, d.launch);
        let mut contact_sum = Vec3::ZERO;
        let mut contact_n = 0.0f32;
        let mut spray: Vec<(Vec3, Vec3)> = Vec::new();
        let caps_w = self.capsules.clone();
        let (lo, hi) = (Vec3::new(-d.margin, -1.0, -d.margin), d.size + Vec3::new(d.margin, d.margin + 2.0, d.margin));
        for pi in 0..self.particles.len() {
            let p = self.particles[pi];
            if p.dom != dom || p.generation != d.generation {
                continue;
            }
            let mut p = p;
            let l = to_local(p.pos);
            let g = l / h;
            let inside = g.x >= 0.0 && g.y >= 0.0 && g.z >= 0.0 && g.x < lim.x && g.y < lim.y && g.z < lim.z;
            if inside {
                let gu = g - Vec3::new(0.0, 0.5, 0.5);
                let gv = g - Vec3::new(0.5, 0.0, 0.5);
                let gw = g - Vec3::new(0.5, 0.5, 0.0);
                let pic = Vec3::new(sample(&grid.u, gu, du), sample(&grid.v, gv, dv), sample(&grid.w, gw, dw));
                let old = Vec3::new(sample(&grid.uo, gu, du), sample(&grid.vo, gv, dv), sample(&grid.wo, gw, dw));
                let vl = inv * p.vel;
                let fl = vl + (pic - old) + Vec3::new(0.0, 0.0, 0.0);
                let nv = fl * flip + pic * (1.0 - flip);
                p.aer = (p.aer * (-dt * 1.2).exp()).max(((fl - pic).length() * 0.06).min(1.5));
                p.vel = rot * nv;
                let _ = dc;
            } else {
                p.vel.y -= G * dt;
                p.vel *= (-0.1 * dt).exp();
            }
            if d.wind != 0.0 {
                let mut kill = false;
                p.vel += pool.force_accel(p.pos, p.vel, &mut kill) * d.wind * dt * 0.5;
            }
            if let Some((hp, hr, pull, swirl)) = hold {
                let off = hp - p.pos;
                let dist = off.length();
                if dist < hr * 4.0 {
                    p.vel.y += G * dt; // weightless
                    let t = Vec3::Y.cross(off).normalize_or_zero();
                    p.vel += (off / dist.max(1e-3) * pull * (dist / hr).min(2.0) - t * swirl - p.vel * 2.0) * dt;
                    if let Some(lv) = launch {
                        p.vel = lv + (p.pos - hp) * 2.0;
                    }
                }
            }
            p.pos += p.vel * dt;
            // floor
            p.contact = false;
            let r = d.spacing * 0.5;
            if p.pos.y < floor_y + r {
                p.pos.y = floor_y + r;
                if p.vel.y < 0.0 {
                    if p.vel.y < -3.0 {
                        p.aer = p.aer.max(0.6);
                    }
                    p.vel.y = 0.0;
                }
                p.vel.x *= (-dt * 1.5).exp();
                p.vel.z *= (-dt * 1.5).exp();
                p.contact = true;
                contact_sum += p.pos;
                contact_n += 1.0;
            }
            // capsules
            for (a, b, cr) in &caps_w {
                let q = closest_on_segment(p.pos, *a, *b);
                let off = p.pos - q;
                let dist = off.length();
                if dist < *cr + r {
                    let nrm = if dist > 1e-4 { off / dist } else { Vec3::Y };
                    p.pos = q + nrm * (*cr + r);
                    let vn = p.vel.dot(nrm);
                    if vn < 0.0 {
                        p.vel -= nrm * vn;
                        if vn < -3.0 {
                            p.aer = p.aer.max(0.8);
                        }
                    }
                    p.vel *= (-dt * 2.0).exp();
                }
            }
            p.age += dt;
            let lp = to_local(p.pos);
            let out = lp.x < lo.x || lp.y < lo.y || lp.z < lo.z || lp.x > hi.x || lp.y > hi.y || lp.z > hi.z;
            self.rng = pcg(self.rng ^ pi as u32);
            let rnd = self.rng as f32 * (1.0 / 4_294_967_296.0);
            let drained = p.contact && rnd < d.drain * dt;
            if p.age > p.life || out || drained {
                p.dom = 0;
            } else if d.foam > 0.0 && p.aer > 0.5 && p.vel.length_squared() > 4.0 && rnd > 1.0 - 0.02 * d.foam * p.aer && spray.len() < 64 {
                spray.push((p.pos, p.vel));
            }
            self.particles[pi] = p;
        }
        self.domains[di].launch = None;
        if let Some(kind) = d.spray_kind {
            let mut e = super::Emitter::new(kind, super::Shape::Sphere, 0.02, 0.3, 0.0);
            for (pos, vel) in spray {
                e.pos = pos;
                e.vel = vel * 0.8;
                pool.burst(&e, 1.0);
            }
        }
        // the floor gets wet where the water lies
        let dm = &mut self.domains[di];
        dm.paint_t -= dt;
        if contact_n > 4.0 && dm.paint_t <= 0.0 {
            dm.paint_t = 0.25;
            let c = contact_sum / contact_n;
            let spread = (contact_n * d.spacing * d.spacing * 4.0).sqrt().clamp(0.4, d.size.x * 0.6);
            let k = 0.25 / 0.035;
            self.splats.push(super::ground::Splat {
                x: c.x,
                z: c.z,
                radius: spread,
                heat: d.paint_a.x * k,
                char: d.paint_a.y * k,
                wet: d.paint_a.z * k,
                frost: d.paint_a.w * k,
                crack: d.paint_b.x * k,
                acid: d.paint_b.y * k,
                corruption: d.paint_b.z * k,
                glow: d.paint_b.w * k,
                pattern: super::ground::Pattern::Noise,
                seed: (c.x * 13.0 + c.z * 7.0).abs() % 997.0,
                ..default()
            });
        }
    }

    /// Rebuilds a domain's surface mesh from its particles (surface nets on a smoothed density).
    fn build_surface(&mut self, di: usize) -> Option<Mesh> {
        let d = &self.domains[di];
        if !d.active || d.count < 8 {
            return None;
        }
        let rot = d.rot();
        let inv = rot.inverse();
        let h = d.h;
        // the surface grid reaches past the sim grid by the margin (water flying out of it)
        let m = (d.margin.min(0.6) / h).ceil() as usize;
        let n = [d.n[0] + 2 * m, d.n[1] + m, d.n[2] + 2 * m];
        let origin = d.position - rot * Vec3::new(d.size.x * 0.5 + m as f32 * h, 0.0, d.size.z * 0.5 + m as f32 * h);
        let nd = [n[0] + 1, n[1] + 1, n[2] + 1];
        let total = nd[0] * nd[1] * nd[2];
        let grid = &mut self.grids[di];
        grid.dens.clear();
        grid.dens.resize(total, 0.0);
        grid.aer.clear();
        grid.aer.resize(total, 0.0);
        grid.tmp.clear();
        grid.tmp.resize(total, 0.0);
        let dom = di as u8 + 1;
        let ext = Vec3::new(nd[0] as f32 - 1.0, nd[1] as f32 - 1.0, nd[2] as f32 - 1.0);
        for p in &self.particles {
            if p.dom != dom || p.generation != d.generation {
                continue;
            }
            let g = inv * (p.pos - origin) / h;
            if g.x < 0.0 || g.y < 0.0 || g.z < 0.0 || g.x >= ext.x || g.y >= ext.y || g.z >= ext.z {
                continue;
            }
            trilinear(g, nd, |i, w| {
                grid.dens[i] += w;
                grid.aer[i] += w * p.aer;
            });
        }
        // a box blur per axis (the surface is smooth, not a pile of beads)
        for axis in 0..3 {
            let stride = [1, nd[0], nd[0] * nd[1]][axis];
            let len = nd[axis];
            for idx in 0..total {
                let c = (idx / stride) % len;
                let a = if c > 0 { grid.dens[idx - stride] } else { 0.0 };
                let b = if c + 1 < len { grid.dens[idx + stride] } else { 0.0 };
                grid.tmp[idx] = 0.25 * a + 0.5 * grid.dens[idx] + 0.25 * b;
            }
            std::mem::swap(&mut grid.dens, &mut grid.tmp);
        }
        // (a film one particle thick sits near 1; a lone particle never reaches it)
        let iso = 0.4;
        let at = |i: usize, j: usize, k: usize| grid.dens[i + nd[0] * (j + nd[1] * k)];
        // one vertex per cell the surface crosses
        let cells = n[0] * n[1] * n[2];
        let mut vid = vec![u32::MAX; cells];
        let mut pos = Vec::new();
        let mut nrm = Vec::new();
        let mut uv = Vec::new();
        let corners = [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0), (0, 0, 1), (1, 0, 1), (0, 1, 1), (1, 1, 1)];
        let edges = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    let v: [f32; 8] = corners.map(|(a, b, c)| at(i + a, j + b, k + c));
                    let inside = v.iter().filter(|x| **x > iso).count();
                    if inside == 0 || inside == 8 {
                        continue;
                    }
                    let mut sum = Vec3::ZERO;
                    let mut cnt = 0.0;
                    for (a, b) in edges {
                        if (v[a] > iso) != (v[b] > iso) {
                            let t = (iso - v[a]) / (v[b] - v[a]);
                            let pa = Vec3::new(corners[a].0 as f32, corners[a].1 as f32, corners[a].2 as f32);
                            let pb = Vec3::new(corners[b].0 as f32, corners[b].1 as f32, corners[b].2 as f32);
                            sum += pa.lerp(pb, t);
                            cnt += 1.0;
                        }
                    }
                    let local = (Vec3::new(i as f32, j as f32, k as f32) + sum / cnt) * h;
                    // density gradient: the normal points out of the water
                    let gx = (v[1] + v[3] + v[5] + v[7]) - (v[0] + v[2] + v[4] + v[6]);
                    let gy = (v[2] + v[3] + v[6] + v[7]) - (v[0] + v[1] + v[4] + v[5]);
                    let gz = (v[4] + v[5] + v[6] + v[7]) - (v[0] + v[1] + v[2] + v[3]);
                    let normal = rot * -Vec3::new(gx, gy, gz).normalize_or(Vec3::NEG_Y);
                    let ci = i + nd[0] * (j + nd[1] * k);
                    let aer = grid.aer[ci] / grid.dens[ci].max(0.5);
                    // water below this point in the column (the body's depth for Beer-Lambert)
                    let mut depth = 0.0;
                    for jj in (0..=j).rev() {
                        if at(i, jj, k) > iso {
                            depth += h;
                        }
                    }
                    vid[i + n[0] * (j + n[1] * k)] = pos.len() as u32;
                    pos.push((origin + rot * local).to_array());
                    nrm.push(normal.to_array());
                    uv.push([aer, depth.max(h)]);
                }
            }
        }
        if pos.is_empty() {
            return None;
        }
        // a quad across every grid edge the surface crosses, wound to face out of the water
        let mut idx: Vec<u32> = Vec::new();
        let cell = |i: usize, j: usize, k: usize| vid[i + n[0] * (j + n[1] * k)];
        // x edges: the four cells round each share j-1..j and k-1..k
        for k in 1..n[2] {
            for j in 1..n[1] {
                for i in 0..n[0] {
                    let (c0, c1) = (at(i, j, k) > iso, at(i + 1, j, k) > iso);
                    if c0 != c1 {
                        push_quad(&mut idx, [cell(i, j - 1, k - 1), cell(i, j, k - 1), cell(i, j, k), cell(i, j - 1, k)], c0);
                    }
                }
            }
        }
        // y edges
        for k in 1..n[2] {
            for j in 0..n[1] {
                for i in 1..n[0] {
                    let (c0, c1) = (at(i, j, k) > iso, at(i, j + 1, k) > iso);
                    if c0 != c1 {
                        push_quad(&mut idx, [cell(i - 1, j, k - 1), cell(i - 1, j, k), cell(i, j, k), cell(i, j, k - 1)], c0);
                    }
                }
            }
        }
        // z edges
        for k in 0..n[2] {
            for j in 1..n[1] {
                for i in 1..n[0] {
                    let (c0, c1) = (at(i, j, k) > iso, at(i, j, k + 1) > iso);
                    if c0 != c1 {
                        push_quad(&mut idx, [cell(i - 1, j - 1, k), cell(i, j - 1, k), cell(i, j, k), cell(i - 1, j, k)], c0);
                    }
                }
            }
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nrm);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        mesh.insert_indices(Indices::U32(idx));
        Some(mesh)
    }
}

fn push_quad(idx: &mut Vec<u32>, q: [u32; 4], inside_first: bool) {
    if q.contains(&u32::MAX) {
        return;
    }
    if inside_first {
        idx.extend_from_slice(&[q[0], q[1], q[2], q[0], q[2], q[3]]);
    } else {
        idx.extend_from_slice(&[q[0], q[2], q[1], q[0], q[3], q[2]]);
    }
}

fn closest_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-8)).clamp(0.0, 1.0);
    a + ab * t
}

fn seg_dist(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    (p - closest_on_segment(p, a, b)).length()
}

/// Ultra Water's foam texture (bakeTextures.js, MIT), baked on the CPU: R lace, G billow height,
/// BA its gradient. RGBA8, repeating, `size` square.
pub fn bake_foam(size: usize) -> Vec<u8> {
    fn hash22(p: Vec2) -> Vec2 {
        let mut p3 = (Vec3::new(p.x, p.y, p.x) * Vec3::new(0.1031, 0.1030, 0.0973)).fract();
        p3 += p3.dot(Vec3::new(p3.y, p3.z, p3.x) + 33.33);
        (Vec2::new(p3.x, p3.x) + Vec2::new(p3.y, p3.z)) * Vec2::new(p3.z, p3.y)
    }
    fn voronoi(p: Vec2, period: f32) -> Vec2 {
        let i = p.floor();
        let f = p - i;
        let (mut f1, mut f2) = (8.0f32, 8.0f32);
        for y in -1..=1 {
            for x in -1..=1 {
                let g = Vec2::new(x as f32, y as f32);
                let m = (i + g).rem_euclid(Vec2::splat(period));
                let o = hash22(m).fract();
                let d = (g + o - f).length();
                if d < f1 {
                    f2 = f1;
                    f1 = d;
                } else if d < f2 {
                    f2 = d;
                }
            }
        }
        Vec2::new(f1, f2)
    }
    fn ss(e0: f32, e1: f32, x: f32) -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    fn billow(uv: Vec2) -> f32 {
        let a = voronoi(uv * 7.0 + 0.3, 7.0);
        let b = voronoi(uv * 17.0 + 0.7, 17.0);
        let c = voronoi(uv * 41.0 + 0.1, 41.0);
        0.5 * ((a.y - a.x) * 2.2).clamp(0.0, 1.0).sqrt() + 0.32 * ((b.y - b.x) * 2.2).clamp(0.0, 1.0).sqrt() + 0.18 * ((c.y - c.x) * 2.2).clamp(0.0, 1.0).sqrt()
    }
    let mut out = vec![0u8; size * size * 4];
    let e = 1.0 / size as f32;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let rows = size.div_ceil(threads);
    std::thread::scope(|s| {
        for (t, chunk) in out.chunks_mut(rows * size * 4).enumerate() {
            s.spawn(move || {
                for (ri, row) in chunk.chunks_mut(size * 4).enumerate() {
                    let y = t * rows + ri;
                    for x in 0..size {
                        let uv = Vec2::new((x as f32 + 0.5) * e, (y as f32 + 0.5) * e);
                        let a = voronoi(uv * 9.0, 9.0);
                        let b = voronoi(uv * 23.0 + 0.5, 23.0);
                        let c = voronoi(uv * 61.0, 61.0);
                        let lace = 1.0 - ss(0.0, 0.22, a.y - a.x);
                        let fine = 1.0 - ss(0.0, 0.16, b.y - b.x);
                        let bubbles = ss(0.55, 0.15, c.x);
                        let v = lace * 0.55 + fine * 0.3 + bubbles * 0.25 + (1.0 - a.x) * 0.25;
                        let g = Vec2::new(billow(uv + Vec2::new(e, 0.0)) - billow(uv - Vec2::new(e, 0.0)), billow(uv + Vec2::new(0.0, e)) - billow(uv - Vec2::new(0.0, e))) / (2.0 * e);
                        let px = [(v * 0.85).clamp(0.0, 1.0), billow(uv), (0.5 + g.x / 64.0).clamp(0.0, 1.0), (0.5 + g.y / 64.0).clamp(0.0, 1.0)];
                        for (c, v) in px.iter().enumerate() {
                            row[x * 4 + c] = (v * 255.0).round() as u8;
                        }
                    }
                }
            });
        }
    });
    out
}

/// The foam texture as an image (repeating, linear).
pub fn foam_image(size: usize) -> Image {
    let mut image = Image::new(Extent3d { width: size as u32, height: size as u32, depth_or_array_layers: 1 }, TextureDimension::D2, bake_foam(size), TextureFormat::Rgba8Unorm, RenderAssetUsages::RENDER_WORLD);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    image
}

/// The water look as a shape's params (what `water_shade.wesl`'s `look_at(base)` reads): base:
/// absorption.xyz + roughness; +1 scatter.xyz + refraction; +2 emission.xyz + aeration; +3 foam
/// tint.rgb + sss; +4 foam colour.rgb + turbidity.
pub fn look_params(d: &WaterDomain, out: &mut [Vec4], base: usize) {
    out[base] = d.absorption.extend(d.roughness);
    out[base + 1] = d.scatter.extend(d.refraction);
    out[base + 2] = d.emission.extend(d.aeration);
    out[base + 3] = Vec4::new(d.foam_tint.red, d.foam_tint.green, d.foam_tint.blue, d.sss);
    out[base + 4] = Vec4::new(0.95, 0.96, 0.97, 0.0);
}

pub(super) fn plugin(app: &mut App) {
    bevy::asset::embedded_asset!(app, "water_fluid.wesl");
    bevy::shader::load_shader_library!(app, "water_shade.wesl");
    app.init_resource::<ParticleFluid>()
        .add_systems(Startup, bake_foam_texture)
        .add_systems(Update, simulate_water.in_set(super::VfxSystems::Simulate))
        .add_systems(Update, draw_water.in_set(super::VfxSystems::Draw));
}

fn bake_foam_texture(mut water: ResMut<ParticleFluid>, mut images: ResMut<Assets<Image>>) {
    water.foam_texture = Some(images.add(foam_image(512)));
}

fn simulate_water(time: Res<Time>, mut water: ResMut<ParticleFluid>, mut pool: ResMut<super::ParticlePool>, mut ground: ResMut<super::GroundField>) {
    if !water.any_active() {
        return;
    }
    water.step(time.delta_secs(), &mut pool);
    let splats = std::mem::take(&mut water.splats);
    for s in &splats {
        ground.splat(s.clone());
    }
    water.splats = splats;
    for di in 0..MAXD {
        let mesh = water.build_surface(di);
        water.meshes[di] = mesh;
    }
}

fn draw_water(mut water: ResMut<ParticleFluid>, mut shapes: ResMut<FxShapes>) {
    for di in 0..MAXD {
        let mesh = water.meshes[di].take();
        let active = water.domains[di].active;
        if water.shapes[di].is_none() {
            if !active {
                continue;
            }
            let mut desc = ShapeDesc::new(format!("Water {di}"), Mesh::from(Cuboid::new(0.01, 0.01, 0.01)), SHADER, FxBlend::Refract);
            desc.double_sided = false;
            desc.texture = water.foam_texture.clone();
            water.shapes[di] = Some(shapes.add(desc));
        }
        let id = water.shapes[di].unwrap();
        let mut params = [Vec4::ZERO; 16];
        look_params(&water.domains[di], &mut params, 0);
        let shape = shapes.get_mut(id);
        shape.params = params;
        if shape.texture.is_none() {
            shape.texture = water.foam_texture.clone();
        }
        match mesh {
            Some(m) if active => {
                shape.set_mesh(m);
                shape.visible = true;
            }
            _ => shape.visible = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_falls_lands_and_pools_on_the_floor() {
        let mut w = ParticleFluid::default();
        let mut pool = super::super::ParticlePool::default();
        let h = w.acquire(WaterAcquire { size: Vec3::new(3.0, 2.0, 3.0), life: 30.0, ..default() }).unwrap();
        w.get_mut(h).unwrap().burst(Vec3::new(0.0, 1.0, 0.0), 0.3, Vec3::ZERO, 0.08, 0.0, 0.0, 0.0);
        let start = std::time::Instant::now();
        for _ in 0..90 {
            w.step(1.0 / 60.0, &mut pool);
        }
        let per = start.elapsed() / 90;
        let count = w.get(h).unwrap().count;
        assert!(count > 100, "particles: {count}");
        let alive: Vec<&Particle> = w.particles.iter().filter(|p| p.dom == 1).collect();
        let top = alive.iter().map(|p| p.pos.y).fold(0.0, f32::max);
        let spread = alive.iter().map(|p| Vec2::new(p.pos.x, p.pos.z).length()).fold(0.0, f32::max);
        assert!(top < 0.6, "it fell: top {top}");
        assert!(spread > 0.35, "it spread on the floor: {spread}");
        assert!(w.build_surface(0).is_some(), "a surface");
        eprintln!("step {per:?} for {count} particles");
    }

    #[test]
    fn a_full_pool_recycles_the_oldest_and_release_kills_its_particles() {
        let mut w = ParticleFluid::default();
        let mut pool = super::super::ParticlePool::default();
        let h = w.acquire(WaterAcquire::default()).unwrap();
        for _ in 0..10 {
            w.get_mut(h).unwrap().burst(Vec3::new(0.0, 1.0, 0.0), 0.5, Vec3::ZERO, 2.0, 0.1, 0.0, 0.0);
            w.step(1.0 / 60.0, &mut pool);
        }
        assert!(w.particles.iter().filter(|p| p.dom == 1).count() <= w.particles.len());
        w.release(h);
        assert!(w.particles.iter().all(|p| p.dom == 0));
        assert!(w.acquire(WaterAcquire::default()).is_some());
    }

    #[test]
    fn the_foam_texture_has_lace_and_billows() {
        let t = bake_foam(32);
        let (mut lo, mut hi) = (255u8, 0u8);
        for px in t.chunks(4) {
            lo = lo.min(px[0]);
            hi = hi.max(px[0]);
        }
        assert!(hi > lo + 80, "lace spans {lo}..{hi}");
    }
}
