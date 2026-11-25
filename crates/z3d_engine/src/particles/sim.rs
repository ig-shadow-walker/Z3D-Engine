//! CPU particles: emitted, moved and aged each frame, the same way every run (each effect has
//! its own random numbers), and turned into the quads the particle shader draws.

use bevy::color::Mix;
use bevy::prelude::*;
use bevy::tasks::{ComputeTaskPool, ParallelSliceMut};

use super::def::{EffectDef, Facing, Shape, SubOn};

/// Small, fast random numbers (SplitMix64), the same from the same seed.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0 to 1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
    /// A direction, evenly over the sphere.
    pub fn direction(&mut self) -> Vec3 {
        let z = self.signed();
        let a = self.unit() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(r * a.cos(), r * a.sin(), z)
    }
}

/// One particle.
#[derive(Debug, Clone)]
pub struct Particle {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    pub life: f32,
    pub size: f32,
    pub rot: f32,
    pub spin: f32,
    pub color: LinearRgba,
    pub frame: f32,
    /// Where it has been (newest last), for trails.
    pub trail: Vec<Vec3>,
    pub collided: bool,
}

/// What happened this frame that sub-effects start from.
#[derive(Debug, Clone, Copy)]
pub struct Happening {
    pub on: SubOn,
    pub at: Vec3,
    pub vel: Vec3,
}

/// A mesh's triangles, for `shape = "mesh"` (area-weighted).
#[derive(Debug, Clone, Default)]
pub struct Surface {
    pub triangles: Vec<[Vec3; 3]>,
    /// Running total of areas.
    pub areas: Vec<f32>,
}

impl Surface {
    pub fn from_mesh(mesh: &Mesh) -> Option<Surface> {
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
        let indices: Vec<usize> = match mesh.indices() {
            Some(i) => i.iter().collect(),
            None => (0..positions.len()).collect(),
        };
        let mut surface = Surface::default();
        let mut total = 0.0;
        for t in indices.chunks_exact(3) {
            let tri = [Vec3::from(positions[t[0]]), Vec3::from(positions[t[1]]), Vec3::from(positions[t[2]])];
            total += (tri[1] - tri[0]).cross(tri[2] - tri[0]).length() * 0.5;
            surface.triangles.push(tri);
            surface.areas.push(total);
        }
        (!surface.triangles.is_empty()).then_some(surface)
    }

    fn sample(&self, rng: &mut Rng) -> (Vec3, Vec3) {
        let total = *self.areas.last().unwrap_or(&0.0);
        let pick = rng.unit() * total;
        let i = self.areas.partition_point(|a| *a < pick).min(self.triangles.len() - 1);
        let [a, b, c] = self.triangles[i];
        let (mut u, mut v) = (rng.unit(), rng.unit());
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        (a + (b - a) * u + (c - a) * v, (b - a).cross(c - a).normalize_or(Vec3::Y))
    }
}

/// An emitter's particles and clock.
pub struct Sim {
    pub particles: Vec<Particle>,
    pub rng: Rng,
    /// Seconds since it started (its delay included).
    pub time: f32,
    /// Particles owed by the rate, not yet whole.
    owed: f32,
    pub last_origin: Option<Vec3>,
    pub happenings: Vec<Happening>,
    pub two_d: bool,
    pub surface: Option<Surface>,
}

/// The entity's scale (its X axis's length).
fn unit_of(transform: &GlobalTransform) -> f32 {
    transform.affine().matrix3.x_axis.length()
}

/// How many times a burst has gone off by `t` seconds into the effect.
fn fires(burst: &super::def::Burst, def: &EffectDef, t: f32) -> u32 {
    if t <= 0.0 {
        return 0;
    }
    let d = def.duration;
    // Within one run of `length` seconds (none: for ever).
    let within = |y: f32, length: Option<f32>| -> u32 {
        // Times strictly before `y`: a burst at 0 goes off in the first frame.
        if y <= burst.at || length.is_some_and(|l| burst.at >= l) {
            return 0;
        }
        if burst.every <= 0.0 {
            return 1;
        }
        let n = ((y - burst.at) / burst.every - 1e-6).ceil().max(1.0) as u32;
        match length {
            Some(l) => n.min(((l - burst.at - 1e-6) / burst.every).floor() as u32 + 1),
            None => n,
        }
    };
    if d > 0.0 && def.looping {
        let cycles = (t / d).floor();
        cycles as u32 * within(d - 1e-6, Some(d)) + within(t - cycles * d, Some(d))
    } else {
        within(t, (d > 0.0).then_some(d))
    }
}

/// Turbulence: a smooth, swirling field (the same in the GPU shader).
pub fn swirl(p: Vec3, t: f32) -> Vec3 {
    Vec3::new(
        (p.y * 1.7 + (p.z * 1.3 + t).cos()).sin(),
        (p.z * 1.9 + (p.x * 1.1 + t).cos()).sin(),
        (p.x * 1.5 + (p.y * 1.2 + t).cos()).sin(),
    )
}

impl Sim {
    pub fn new(seed: u64, two_d: bool) -> Sim {
        Sim { particles: Vec::new(), rng: Rng::new(seed), time: 0.0, owed: 0.0, last_origin: None, happenings: Vec::new(), two_d, surface: None }
    }

    /// Whether it's still emitting.
    pub fn emitting(&self, def: &EffectDef) -> bool {
        let t = self.time - def.delay;
        t >= 0.0 && (def.duration <= 0.0 || def.looping || t < def.duration)
    }

    /// Done for good: not looping, past its duration, nothing alive.
    pub fn finished(&self, def: &EffectDef) -> bool {
        def.duration > 0.0 && !def.looping && self.time - def.delay >= def.duration && self.particles.is_empty()
    }

    /// Runs `dt` seconds: emits (no more than `room`), moves, ages. `transform` is the
    /// emitter's; particles live in world space, or the emitter's (local). Returns how many it
    /// emitted, and how many it would have without the budget.
    pub fn step(&mut self, def: &EffectDef, dt: f32, transform: &GlobalTransform, room: u32, playing: bool, collide: &mut dyn FnMut(Vec3, Vec3) -> Option<(Vec3, Vec3)>) -> (u32, u32) {
        self.happenings.clear();
        let origin = transform.translation();
        let emitter_velocity = match self.last_origin {
            Some(last) if dt > 0.0 => (origin - last) / dt,
            _ => Vec3::ZERO,
        };
        self.last_origin = Some(origin);
        let before = self.time - def.delay;
        self.time += dt;
        let now = self.time - def.delay;

        // How many to emit: the rate's, and bursts due.
        let mut wanted = 0u32;
        if playing && now >= 0.0 {
            let running = def.duration <= 0.0 || def.looping || now < def.duration;
            if running {
                self.owed += def.rate * dt;
                wanted += self.owed.floor() as u32;
                self.owed = self.owed.fract();
            }
            for burst in &def.bursts {
                let fired = fires(burst, def, now) - fires(burst, def, before);
                wanted += burst.count * fired;
            }
        }
        let cap = def.capacity().saturating_sub(self.particles.len() as u32);
        let wanted = wanted.min(cap);
        let emit = wanted.min(room);
        for _ in 0..emit {
            self.spawn(def, transform, emitter_velocity);
        }

        // Move and age, on every core.
        let world = def.world_space;
        // A scaled entity scales its effect (in world space: here; in local space the drawing
        // does it).
        let unit = if world { unit_of(transform) } else { 1.0 };
        let to_local = if world { Mat3::IDENTITY } else { Mat3::from_quat(transform.rotation()).transpose() };
        let gravity = to_local * def.gravity * unit;
        let wind = to_local * def.wind * unit;
        let attractors: Vec<(Vec3, f32, f32)> =
            def.attractors.iter().map(|a| (if world { transform.transform_point(a.at) } else { a.at }, a.strength * unit, a.radius * unit)).collect();
        let turbulence = def.turbulence.map(|t| super::def::Turbulence { strength: t.strength * unit, scale: t.scale / unit.max(1e-6), speed: t.speed });
        let drag = (-def.drag * dt).exp();
        let time = self.time;
        let two_d = self.two_d;
        let trail_length = def.trail.map(|t| t.length);
        let pool = ComputeTaskPool::get_or_init(Default::default);
        self.particles.par_chunk_map_mut(pool, 1024, |_, chunk| {
            for p in chunk {
                let mut acc = gravity;
                if let Some(t) = turbulence {
                    acc += swirl(p.pos * t.scale, time * t.speed) * t.strength;
                }
                for (at, strength, radius) in &attractors {
                    let d = *at - p.pos;
                    let len = d.length();
                    if len < *radius && len > 1e-4 {
                        acc += d / len * strength * (1.0 - len / radius);
                    }
                }
                p.vel += (acc + wind * def.drag) * dt;
                p.vel *= drag;
                if two_d {
                    p.vel.z = 0.0;
                }
                p.pos += p.vel * dt;
                p.age += dt;
                p.rot += p.spin * dt;
                if let Some(length) = trail_length {
                    p.trail.push(p.pos);
                    let keep = ((length / dt.max(1e-3)).ceil() as usize).clamp(2, 64);
                    if p.trail.len() > keep {
                        let extra = p.trail.len() - keep;
                        p.trail.drain(..extra);
                    }
                }
            }
        });

        // Collisions.
        if let Some(c) = def.collide {
            let mut i = 0;
            while i < self.particles.len() {
                let p = &mut self.particles[i];
                let world_pos = if world { p.pos } else { transform.transform_point(p.pos) };
                let mut hit = None;
                if let Some(h) = c.plane
                    && world_pos.y < h
                {
                    hit = Some((Vec3::new(world_pos.x, h, world_pos.z), Vec3::Y));
                }
                if hit.is_none() && c.physics {
                    let back = world_pos - (if world { p.vel } else { transform.affine().transform_vector3(p.vel) }) * dt;
                    hit = collide(back, world_pos);
                }
                if let Some((at, normal)) = hit {
                    let vel_world = if world { p.vel } else { transform.affine().transform_vector3(p.vel) };
                    // Only hits that matter: resting on a surface isn't hitting it again.
                    if vel_world.dot(normal) < -0.5 || !p.collided {
                        self.happenings.push(Happening { on: SubOn::Collide, at, vel: vel_world });
                    }
                    if c.die {
                        p.age = p.life + 1.0;
                    } else {
                        let into = vel_world.dot(normal);
                        let mut v = vel_world;
                        if into < 0.0 {
                            let along = v - normal * into;
                            v = along * (1.0 - c.friction) - normal * into * c.bounce;
                        }
                        let at = at + normal * 1e-3;
                        p.pos = if world { at } else { transform.affine().inverse().transform_point3(at) };
                        p.vel = if world { v } else { transform.affine().inverse().transform_vector3(v) };
                    }
                    p.collided = true;
                }
                i += 1;
            }
        }

        // The dead go (their deaths noted for sub-effects).
        let wants_deaths = def.subs.iter().any(|s| s.on == SubOn::Death);
        let mut i = 0;
        while i < self.particles.len() {
            if self.particles[i].age >= self.particles[i].life {
                let p = self.particles.swap_remove(i);
                if wants_deaths {
                    let at = if world { p.pos } else { transform.transform_point(p.pos) };
                    self.happenings.push(Happening { on: SubOn::Death, at, vel: p.vel });
                }
            } else {
                i += 1;
            }
        }
        (emit, wanted)
    }

    /// One new particle.
    pub fn spawn(&mut self, def: &EffectDef, transform: &GlobalTransform, emitter_velocity: Vec3) {
        let rng = &mut self.rng;
        let (mut pos, mut dir) = shape_point(&def.shape, def.direction, def.spread, rng, self.two_d, self.surface.as_ref());
        if self.two_d {
            pos.z = 0.0;
            dir.z = 0.0;
            dir = dir.normalize_or(Vec3::Y);
        }
        let speed = def.speed.at(rng.unit());
        let mut vel = dir * speed;
        let mut unit = 1.0;
        if def.world_space {
            pos = transform.transform_point(pos);
            vel = transform.affine().transform_vector3(vel) + emitter_velocity * def.inherit;
            unit = unit_of(transform);
        }
        let _ = speed;
        let pick = rng.unit();
        let color = def.color.0.mix(&def.color.1, pick);
        let frames = (def.look.frames.x * def.look.frames.y) as f32;
        let frame = if def.look.random_frame { (rng.unit() * frames).floor() } else { 0.0 };
        let p = Particle {
            pos,
            vel,
            age: 0.0,
            life: def.lifetime.at(rng.unit()),
            size: def.size.at(rng.unit()) * unit,
            rot: def.rotation.at(rng.unit()).to_radians(),
            spin: def.spin.at(rng.unit()).to_radians(),
            color,
            frame,
            trail: Vec::new(),
            collided: false,
        };
        if def.subs.iter().any(|s| s.on == SubOn::Birth) {
            let at = if def.world_space { p.pos } else { transform.transform_point(p.pos) };
            self.happenings.push(Happening { on: SubOn::Birth, at, vel: p.vel });
        }
        self.particles.push(p);
    }

    /// Spawns particles of this (sub-)effect at a point in the world.
    pub fn burst_at(&mut self, def: &EffectDef, at: Vec3, count: u32, room: u32) -> u32 {
        let n = count.min(room).min(def.capacity().saturating_sub(self.particles.len() as u32));
        let transform = GlobalTransform::from_translation(at);
        for _ in 0..n {
            self.spawn(def, &transform, Vec3::ZERO);
        }
        n
    }
}

/// A point in an emitter's shape, and the way a particle from it goes (in its local space).
pub fn shape_point(shape: &Shape, direction: Vec3, spread: f32, rng: &mut Rng, two_d: bool, surface: Option<&Surface>) -> (Vec3, Vec3) {
    let spread_dir = |rng: &mut Rng, axis: Vec3, degrees: f32| -> Vec3 {
        if degrees <= 0.0 {
            return axis;
        }
        let cos_max = degrees.min(180.0).to_radians().cos();
        let z = 1.0 - rng.unit() * (1.0 - cos_max);
        let a = rng.unit() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let local = Vec3::new(r * a.cos(), r * a.sin(), z);
        Quat::from_rotation_arc(Vec3::Z, axis) * local
    };
    let in_disc = |rng: &mut Rng, radius: f32, edge: bool| -> Vec2 {
        let a = rng.unit() * std::f32::consts::TAU;
        let r = if edge { radius } else { radius * rng.unit().sqrt() };
        Vec2::new(a.cos(), a.sin()) * r
    };
    match shape {
        Shape::Point => (Vec3::ZERO, spread_dir(rng, direction, spread)),
        Shape::Sphere { radius, surface } | Shape::Hemisphere { radius, surface } => {
            let mut d = rng.direction();
            if two_d {
                d.z = 0.0;
                d = d.normalize_or(Vec3::Y);
            }
            if matches!(shape, Shape::Hemisphere { .. }) {
                d.y = d.y.abs();
            }
            let r = if *surface { *radius } else { radius * rng.unit().cbrt() };
            (d * r, d)
        }
        Shape::Cone { radius, angle } => {
            let base = if two_d { Vec2::new(rng.signed() * radius, 0.0) } else { in_disc(rng, *radius, false) };
            let pos = Vec3::new(base.x, 0.0, base.y);
            let dir = if two_d {
                let a = rng.signed() * angle.to_radians();
                Vec3::new(a.sin(), a.cos(), 0.0)
            } else {
                spread_dir(rng, Vec3::Y, *angle)
            };
            (pos, dir)
        }
        Shape::Box { size } => (Vec3::new(rng.signed(), rng.signed(), rng.signed()) * *size * 0.5, spread_dir(rng, direction, spread)),
        Shape::Circle { radius, surface } => {
            let p = in_disc(rng, *radius, *surface);
            let pos = if two_d { Vec3::new(p.x, p.y, 0.0) } else { Vec3::new(p.x, 0.0, p.y) };
            let out = pos.normalize_or(direction);
            (pos, if spread > 0.0 { spread_dir(rng, direction, spread) } else { out })
        }
        Shape::Line { length } => (Vec3::new(rng.signed() * length * 0.5, 0.0, 0.0), spread_dir(rng, direction, spread)),
        Shape::Mesh { .. } => match surface {
            Some(s) => {
                let (p, n) = s.sample(rng);
                (p, if spread > 0.0 { spread_dir(rng, n, spread) } else { n })
            }
            None => (Vec3::ZERO, direction),
        },
    }
}

/// The vertex data for CPU particles: four corners each (and trail segments).
#[derive(Default)]
pub struct Quads {
    pub center: Vec<[f32; 3]>,
    pub corner: Vec<[f32; 2]>,
    pub color: Vec<[f32; 4]>,
    /// size, rotation, frame, kind (0 particle, 1 trail segment).
    pub data: Vec<[f32; 4]>,
    /// Velocity (or a trail segment's span).
    pub velocity: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub min: Vec3,
    pub max: Vec3,
}

const CORNERS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

impl Quads {
    fn quad(&mut self, center: Vec3, color: LinearRgba, data: [f32; 4], velocity: Vec3) {
        let base = self.center.len() as u32;
        for corner in CORNERS {
            self.center.push(center.to_array());
            self.corner.push(corner);
            self.color.push(color.to_f32_array());
            self.data.push(data);
            self.velocity.push(velocity.to_array());
        }
        self.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        let reach = Vec3::splat(data[0] + velocity.length() * 0.5);
        self.min = self.min.min(center - reach);
        self.max = self.max.max(center + reach);
    }

    /// Builds them from the particles (oldest drawn first; transparent sorting is per effect).
    pub fn build(def: &EffectDef, particles: &[Particle]) -> Quads {
        let mut q = Quads { min: Vec3::splat(f32::MAX), max: Vec3::splat(f32::MIN), ..default() };
        let n = particles.len();
        q.center.reserve(n * 4);
        q.indices.reserve(n * 6);
        let frames = (def.look.frames.x * def.look.frames.y).max(1) as f32;
        for p in particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            let size = p.size * def.size_at(t);
            let color = multiply(p.color, def.color_at(t));
            let frame = if frames > 1.0 {
                if def.look.fps > 0.0 { (p.frame + p.age * def.look.fps) % frames } else if def.look.random_frame { p.frame } else { (t * frames).min(frames - 1.0) }
            } else {
                0.0
            };
            q.quad(p.pos, color, [size, p.rot, frame.floor(), 0.0], p.vel);
            if let Some(trail) = def.trail
                && p.trail.len() >= 2
            {
                let segments = p.trail.len() - 1;
                for (k, w) in p.trail.windows(2).enumerate() {
                    let fade = (k + 1) as f32 / segments as f32;
                    let mut c = color;
                    c.alpha *= fade;
                    let span = w[1] - w[0];
                    q.quad((w[0] + w[1]) * 0.5, c, [size * trail.width, 0.0, 0.0, 1.0], span);
                }
            }
        }
        if n == 0 {
            q.min = Vec3::ZERO;
            q.max = Vec3::ZERO;
        }
        q
    }
}

pub fn multiply(a: LinearRgba, b: LinearRgba) -> LinearRgba {
    LinearRgba::new(a.red * b.red, a.green * b.green, a.blue * b.blue, a.alpha * b.alpha)
}

/// Mesh particles: each particle's copy of the mesh, placed, turned and sized, with its colour.
pub fn mesh_particles(def: &EffectDef, particles: &[Particle], mesh: &Mesh) -> Option<Mesh> {
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    let normals: Vec<[f32; 3]> = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(|n| n.as_float3()).map(|n| n.to_vec()).unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions.len()]);
    let indices: Vec<u32> = match mesh.indices() {
        Some(i) => i.iter().map(|i| i as u32).collect(),
        None => (0..positions.len() as u32).collect(),
    };
    let mut out_p = Vec::with_capacity(particles.len() * positions.len());
    let mut out_n = Vec::with_capacity(out_p.capacity());
    let mut out_c = Vec::with_capacity(out_p.capacity());
    let mut out_i = Vec::with_capacity(particles.len() * indices.len());
    for p in particles {
        let t = (p.age / p.life).clamp(0.0, 1.0);
        let size = p.size * def.size_at(t);
        let color = multiply(p.color, def.color_at(t)).to_f32_array();
        let axis = Vec3::new((p.spin * 7.3).sin(), 1.0, (p.spin * 3.1).cos()).normalize();
        let rotation = Quat::from_axis_angle(axis, p.rot);
        let base = out_p.len() as u32;
        for (v, n) in positions.iter().zip(&normals) {
            out_p.push((p.pos + rotation * (Vec3::from(*v) * size)).to_array());
            out_n.push((rotation * Vec3::from(*n)).to_array());
            out_c.push(color);
        }
        out_i.extend(indices.iter().map(|i| base + i));
    }
    let mut built = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::default());
    built.insert_attribute(Mesh::ATTRIBUTE_POSITION, out_p);
    built.insert_attribute(Mesh::ATTRIBUTE_NORMAL, out_n);
    built.insert_attribute(Mesh::ATTRIBUTE_COLOR, out_c);
    built.insert_indices(bevy::mesh::Indices::U32(out_i));
    Some(built)
}

/// Whether particles face the camera in the shader (everything but mesh particles).
pub fn uses_quads(def: &EffectDef) -> bool {
    def.look.facing != Facing::Mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(def: &EffectDef, seconds: f32, seed: u64) -> Sim {
        let mut sim = Sim::new(seed, false);
        let t = GlobalTransform::IDENTITY;
        let steps = (seconds * 60.0).round() as usize;
        for _ in 0..steps {
            sim.step(def, 1.0 / 60.0, &t, u32::MAX, true, &mut |_, _| None);
        }
        sim
    }

    #[test]
    fn the_same_every_run() {
        let def = EffectDef::parse("preset = \"fire\"").unwrap();
        let (a, b) = (run(&def, 1.0, 7), run(&def, 1.0, 7));
        assert!(!a.particles.is_empty());
        assert_eq!(a.particles.len(), b.particles.len());
        assert!(a.particles.iter().zip(&b.particles).all(|(p, q)| p.pos == q.pos && p.vel == q.vel));
        assert_ne!(run(&def, 1.0, 8).particles[0].pos, a.particles[0].pos, "another seed, other particles");
    }

    #[test]
    fn rate_bursts_and_lifetime() {
        let def = EffectDef::parse("[emit]\nrate = 30\nbursts = [{ at = 0.5, count = 10 }]\n[start]\nlifetime = 10").unwrap();
        assert_eq!(run(&def, 0.4, 1).particles.len(), 12);
        assert_eq!(run(&def, 0.6, 1).particles.len(), 18 + 10, "the burst at 0.5 s");
        let short = EffectDef::parse("[emit]\nrate = 10\n[start]\nlifetime = 0.5").unwrap();
        let n = run(&short, 3.0, 1).particles.len();
        assert!((4..=6).contains(&n), "rate × lifetime alive: {n}");
        let once = EffectDef::parse("duration = 1\nlooping = false\n[emit]\nrate = 10\n[start]\nlifetime = 0.2").unwrap();
        let sim = run(&once, 2.0, 1);
        assert!(sim.finished(&once));
    }

    #[test]
    fn falls_and_bounces_on_a_floor() {
        let def = EffectDef::parse("[emit]\nrate = 0\nbursts = [{ at = 0, count = 1 }]\nspread = 0\ndirection = [0, 1, 0]\n[start]\nspeed = 0\nlifetime = 10\n[forces]\ngravity = [0, -10, 0]\n[collide]\nplane = -1\nbounce = 0.5").unwrap();
        let sim = run(&def, 0.5, 1);
        assert!((sim.particles[0].pos.y + 1.0).abs() < 0.3, "it reached the floor: {}", sim.particles[0].pos);
        let sim = run(&def, 3.0, 1);
        assert!(sim.particles[0].pos.y >= -1.0 - 1e-3, "and stays on it: {}", sim.particles[0].pos);
    }

    #[test]
    fn deaths_start_sub_effects() {
        let def = EffectDef::parse("[emit]\nrate = 20\n[start]\nlifetime = 0.1\n[[sub]]\non = \"death\"\neffect = \"preset:hit\"\ncount = 3").unwrap();
        let mut sim = Sim::new(1, false);
        let mut deaths = 0;
        for _ in 0..60 {
            sim.step(&def, 1.0 / 60.0, &GlobalTransform::IDENTITY, u32::MAX, true, &mut |_, _| None);
            deaths += sim.happenings.iter().filter(|h| h.on == SubOn::Death).count();
        }
        assert!(deaths >= 15, "{deaths}");
    }

    #[test]
    fn quads_for_particles_and_trails() {
        let def = EffectDef::parse("[emit]\nrate = 10\n[start]\nlifetime = 5\n[trail]\nlength = 0.2").unwrap();
        let sim = run(&def, 1.0, 1);
        let q = Quads::build(&def, &sim.particles);
        assert!(q.center.len() > sim.particles.len() * 4, "trail segments too");
        assert_eq!(q.indices.len() * 4, q.center.len() * 6);
    }
}
