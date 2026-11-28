//! Swarms: thousands of agents flocking (insects, embers, birds), after Ultra Elements' GPU agent
//! engine (plague-swarm.glsl.js, shared by Plague Swarm and Ember Swarm), on the CPU.
//!
//! - Each agent has a position, velocity, age and state: 0 unborn, 1 flying, 2 landed or clinging,
//!   3 falling, 4 resting, 5 spent (never back until [`Swarm::reset`]). Agent `i` is born when its
//!   hash is below [`Swarm::spawn_frac`], so an effect grows its swarm by ramping one number.
//! - The flocking grid: every flying agent adds (velocity, 1) to one cell of a 32³ grid that
//!   follows the swarm ([`Swarm::grid_box`]: min corner, cell size). [`SwarmGrid::at`] reads it back
//!   trilinearly: mean velocity is alignment, density gradients at two scales are separation and
//!   cohesion ([`SwarmGrid::boids`]). O(N), no neighbour lists: particle-in-cell boids.
//! - The effect brings the behaviour ([`SwarmBehaviour`]: spawn and step) and draws the agents,
//!   usually through [`super::ParticlePool::set_external`].
//!
//! The hashes are the original's (Dave Hoskins' hash41 at the same offsets), so agent `i` makes
//! the same choices as there.

use bevy::prelude::*;

/// Cells along each side of the flocking grid.
pub const GN: usize = 32;

/// One agent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Agent {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    /// 0 unborn, 1 flying, 2 landed or clinging, 3 falling, 4 resting, 5 spent.
    pub state: u8,
}

/// The flocking grid as behaviours read it.
pub struct SwarmGrid {
    /// Min corner xyz, cell size (m).
    pub bx: Vec4,
    cells: Vec<Vec4>,
}

impl SwarmGrid {
    fn cell(&self, x: usize, y: usize, z: usize) -> Vec4 {
        self.cells[(z * GN + y) * GN + x]
    }

    /// Velocity sum xyz and agent count round `p`, trilinear (zero outside the grid).
    pub fn at(&self, p: Vec3) -> Vec4 {
        let c = (p - self.bx.truncate()) / self.bx.w.max(1e-6) - 0.5;
        let top = GN as f32 - 0.5;
        if c.x < -0.5 || c.y < -0.5 || c.z < -0.5 || c.x > top || c.y > top || c.z > top {
            return Vec4::ZERO;
        }
        let c = c.clamp(Vec3::ZERO, Vec3::splat(GN as f32 - 1.0));
        let i = c.floor();
        let f = c - i;
        let (x0, y0, z0) = (i.x as usize, i.y as usize, i.z as usize);
        let (x1, y1, z1) = ((x0 + 1).min(GN - 1), (y0 + 1).min(GN - 1), (z0 + 1).min(GN - 1));
        let lerp = |a: Vec4, b: Vec4, t: f32| a + (b - a) * t;
        let y_0 = lerp(lerp(self.cell(x0, y0, z0), self.cell(x1, y0, z0), f.x), lerp(self.cell(x0, y1, z0), self.cell(x1, y1, z0), f.x), f.y);
        let y_1 = lerp(lerp(self.cell(x0, y0, z1), self.cell(x1, y0, z1), f.x), lerp(self.cell(x0, y1, z1), self.cell(x1, y1, z1), f.x), f.y);
        lerp(y_0, y_1, f.z)
    }

    /// The agent count round `p`.
    pub fn n(&self, p: Vec3) -> f32 {
        self.at(p).w
    }

    /// Boids on the grid (the original's boidAccel): `flock` = (alignment, separation, cohesion,
    /// -), `rest` the rest density (agents per cell).
    pub fn boids(&self, p: Vec3, v: Vec3, flock: Vec4, rest: f32) -> Vec3 {
        let g = self.at(p);
        let n = g.w;
        let c = self.bx.w;
        let mut acc = flock.x * (g.truncate() / n.max(1e-3) - v) * smoothstep(0.5, 3.0, n);
        let grad = |s: f32| {
            let (ex, ey, ez) = (Vec3::X * c * s, Vec3::Y * c * s, Vec3::Z * c * s);
            Vec3::new(self.n(p + ex) - self.n(p - ex), self.n(p + ey) - self.n(p - ey), self.n(p + ez) - self.n(p - ez)) * 0.5 / rest
        };
        acc -= flock.y * grad(1.0) * smoothstep(0.25 * rest, 1.2 * rest, n);
        acc += flock.z * grad(2.5) * (1.0 - smoothstep(0.4 * rest, 1.5 * rest, n));
        acc
    }
}

/// What a swarm's agents do: the effect's own rules.
pub trait SwarmBehaviour {
    /// A new agent (`h` its hash): where it starts and how fast.
    fn spawn(&mut self, idx: usize, h: Vec4, p: &mut Vec3, v: &mut Vec3);
    /// One step of a live agent (state 1 to 4).
    fn step(&mut self, grid: &SwarmGrid, idx: usize, h: Vec4, a: &mut Agent, dt: f32);
}

/// A swarm.
pub struct Swarm {
    pub agents: Vec<Agent>,
    /// The share of agents born so far (0..1).
    pub spawn_frac: f32,
    /// The flocking grid's min corner xyz and cell size (m); move it with the swarm.
    pub grid: SwarmGrid,
}

impl Swarm {
    pub fn new(count: usize) -> Self {
        Swarm { agents: vec![Agent::default(); count], spawn_frac: 0.0, grid: SwarmGrid { bx: Vec4::new(-8.0, 0.0, -8.0, 0.5), cells: vec![Vec4::ZERO; GN * GN * GN] } }
    }

    /// Every agent unborn again.
    pub fn reset(&mut self) {
        self.agents.fill(Agent::default());
        self.spawn_frac = 0.0;
    }

    /// The grid box: min corner and cell size.
    pub fn grid_box(&mut self) -> &mut Vec4 {
        &mut self.grid.bx
    }

    /// Splats the flying agents into the grid, then steps every agent.
    pub fn step(&mut self, behaviour: &mut impl SwarmBehaviour, dt: f32) {
        self.grid.cells.fill(Vec4::ZERO);
        let bx = self.grid.bx;
        for a in &self.agents {
            if a.state != 1 {
                continue;
            }
            let c = ((a.pos - bx.truncate()) / bx.w.max(1e-6)).floor();
            if c.x < 0.0 || c.y < 0.0 || c.z < 0.0 || c.x >= GN as f32 || c.y >= GN as f32 || c.z >= GN as f32 {
                continue;
            }
            let i = (c.z as usize * GN + c.y as usize) * GN + c.x as usize;
            self.grid.cells[i] += a.vel.extend(1.0);
        }
        for (idx, a) in self.agents.iter_mut().enumerate() {
            let h = swarm_hash(idx);
            if a.state == 0 {
                if h.x >= self.spawn_frac {
                    continue;
                }
                a.state = 1;
                a.age = 0.0;
                behaviour.spawn(idx, h, &mut a.pos, &mut a.vel);
            } else if a.state >= 5 {
                continue;
            } else {
                a.age += dt;
                behaviour.step(&self.grid, idx, h, a, dt);
            }
            if !a.pos.is_finite() || !a.vel.is_finite() || a.pos.length_squared() >= 1e12 || a.vel.length_squared() >= 1e12 {
                *a = Agent { pos: Vec3::new(0.0, -100.0, 0.0), vel: Vec3::ZERO, age: 0.0, state: 5 };
            }
        }
    }
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// Dave Hoskins' hash41 (as the original's shaders).
pub fn hash41(p: f32) -> Vec4 {
    let mut p4 = Vec4::splat(p) * Vec4::new(0.1031, 0.1030, 0.0973, 0.1099);
    p4 = Vec4::new(fract(p4.x), fract(p4.y), fract(p4.z), fract(p4.w));
    let d = p4.dot(Vec4::new(p4.w, p4.z, p4.x, p4.y) + 33.33);
    p4 += d;
    let v = (Vec4::new(p4.x, p4.x, p4.y, p4.z) + Vec4::new(p4.y, p4.z, p4.z, p4.w)) * Vec4::new(p4.z, p4.y, p4.w, p4.x);
    Vec4::new(fract(v.x), fract(v.y), fract(v.z), fract(v.w))
}

/// Dave Hoskins' hash31.
pub fn hash31(p: f32) -> Vec3 {
    let mut p3 = Vec3::splat(p) * Vec3::new(0.1031, 0.1030, 0.0973);
    p3 = Vec3::new(fract(p3.x), fract(p3.y), fract(p3.z));
    p3 += p3.dot(Vec3::new(p3.y, p3.z, p3.x) + 33.33);
    let v = (Vec3::new(p3.x, p3.x, p3.y) + Vec3::new(p3.y, p3.z, p3.z)) * Vec3::new(p3.z, p3.y, p3.x);
    Vec3::new(fract(v.x), fract(v.y), fract(v.z))
}

/// Dave Hoskins' hash12.
pub fn hash12(p: Vec2) -> f32 {
    let mut p3 = Vec3::new(p.x, p.y, p.x) * 0.1031;
    p3 = Vec3::new(fract(p3.x), fract(p3.y), fract(p3.z));
    p3 += p3.dot(Vec3::new(p3.y, p3.z, p3.x) + 33.33);
    fract((p3.x + p3.y) * p3.z)
}

/// Agent `i`'s hashes (the original's swarmHash, swarmHash2, swarmHash3).
pub fn swarm_hash(i: usize) -> Vec4 {
    hash41(i as f32 * 0.618_034 + 0.37)
}
pub fn swarm_hash2(i: usize) -> Vec4 {
    hash41(i as f32 * 0.414_213_6 + 11.3)
}
pub fn swarm_hash3(i: usize) -> Vec4 {
    hash41(i as f32 * 0.271_828_1 + 5.1)
}

pub fn random_on_sphere(r: Vec2) -> Vec3 {
    let z = r.x * 2.0 - 1.0;
    let a = r.y * std::f32::consts::TAU;
    let s = (1.0 - z * z).max(0.0).sqrt();
    Vec3::new(s * a.cos(), z, s * a.sin())
}

pub fn random_in_sphere(r: Vec3) -> Vec3 {
    random_on_sphere(Vec2::new(r.x, r.y)) * r.z.max(0.0).cbrt()
}

/// The shaders' curl3 on the CPU: the engine's curl noise at the baked texture's scale (4 cells a
/// unit), about -1..1.
pub fn curl3(p: Vec3) -> Vec3 {
    super::noise::curl3(p * 4.0)
}

/// The shaders' noise3 on the CPU, 0..1 (4 cells a unit).
pub fn noise3(p: Vec3) -> f32 {
    super::noise::noise3(p * 4.0, 7) * 0.5 + 0.5
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Drift;
    impl SwarmBehaviour for Drift {
        fn spawn(&mut self, _: usize, h: Vec4, p: &mut Vec3, v: &mut Vec3) {
            *p = Vec3::new(h.y, 1.0, h.z);
            *v = Vec3::X;
        }
        fn step(&mut self, grid: &SwarmGrid, _: usize, _: Vec4, a: &mut Agent, dt: f32) {
            a.vel += grid.boids(a.pos, a.vel, Vec4::new(1.0, 1.0, 1.0, 0.0), 4.0) * dt;
            a.pos += a.vel * dt;
        }
    }

    #[test]
    fn agents_are_born_by_share_and_the_grid_counts_them() {
        let mut s = Swarm::new(1000);
        s.grid.bx = Vec4::new(-1.0, 0.0, -1.0, 0.1);
        s.spawn_frac = 0.5;
        s.step(&mut Drift, 0.016);
        let born = s.agents.iter().filter(|a| a.state == 1).count();
        assert!((400..600).contains(&born), "{born} born at half");
        s.step(&mut Drift, 0.016);
        let total: f32 = s.grid.cells.iter().map(|c| c.w).sum();
        assert_eq!(total as usize, born);
        let h = hash41(0.37);
        assert!(h.min_element() >= 0.0 && h.max_element() < 1.0);
    }
}
