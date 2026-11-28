//! The effect particle pool: one pool for every effect, steered from code every frame.
//!
//! Behaviour lives in particle **kinds** (data, not code): a spark bounces off the floor and
//! cools, smoke rises and curls, a mote is pulled in by a force. Code registers kinds once
//! (usually from a pack's files) and then emits from **emitters**: a shape (sphere, shell, disk,
//! ring, line, cone) at a position, with a speed, in bursts or at a rate. Everything runs on the
//! game's clock and repeats exactly for a seed.
//!
//! Three looks: `glow` (bright additive sparks, stretched along their motion), `media` (soft
//! puffs of smoke, cloud and glowing air, lit by the sun) and `debris` (drawn like glow for now).
//! This is the CPU path (every feature, the same everywhere); a GPU path for very large counts
//! follows the same rules.

use std::collections::HashMap;

use bevy::color::{Color, LinearRgba, Srgba};
use bevy::math::Vec3;
use bevy::prelude::*;
use serde::Deserialize;

use super::noise::{curl3, pcg, urand};

/// How a kind is drawn.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default, Reflect)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    /// Bright, additive, stretched along the motion: sparks, embers, motes.
    #[default]
    Glow,
    /// Soft puffs: smoke, clouds, steam, glowing air.
    Media,
    /// Chunks (drawn like glow until meshes come).
    Debris,
}

/// What a particle kind does over its life. Every field has a default, so a kind names only
/// what it changes. In a pack's files: `[kinds.spark]` with `style = "glow"`, `drag = 0.4`, ...
#[derive(Deserialize, Clone, Debug, PartialEq, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct Kind {
    pub style: Style,
    /// Slowing, per second.
    pub drag: f32,
    /// Downwards acceleration (9.8 falls like a stone).
    pub gravity: f32,
    /// Upwards acceleration, fading over its life (hot air, smoke).
    pub buoyancy: f32,
    /// How strongly curl noise swirls it.
    pub curl: f32,
    /// The size of the swirls (smaller is wider).
    pub curl_scale: f32,
    /// How much forces (attractors, wind, vortices) move it.
    pub force_response: f32,
    /// Bounciness off the floor, 0 to 1; below 0, it passes through.
    pub restitution: f32,
    /// Speed lost along the floor when it bounces, 0 to 1.
    pub friction: f32,
    /// Seconds it lives: a random time between the two.
    pub life: [f32; 2],
    /// Size at birth and at death (metres across).
    pub size: [f32; 2],
    /// Size over life: 1 straight, above 1 grows late.
    pub size_pow: f32,
    /// Glow: how long the streak is, per unit of speed.
    pub stretch: f32,
    /// Brightness (above 1 blooms). Media: 0 means lit by the sun instead of glowing.
    pub emissive: f32,
    /// Colour at birth and at death ("#rrggbb").
    pub color: [String; 2],
    /// Opacity at birth and at death.
    pub alpha: [f32; 2],
    /// Share of its life spent fading in, and out.
    pub fade_in: f32,
    pub fade_out: f32,
    /// Media: how thick the puff is.
    pub density: f32,
    /// Media: how ragged and eaten-away its edge is, 0 to 1.
    pub erosion: f32,
    /// Media: how much light it catches.
    pub light_response: f32,
    /// Flickering, 0 to 1.
    pub flicker: f32,
    /// On touching the floor: becomes this kind (an ember into smoulder, a drop into a splash).
    pub morph: Option<String>,
    /// On touching the floor: dies.
    pub kill_on_collide: bool,
    /// A blackbody's temperature at birth and at death (kelvin), instead of `color`: hot starts
    /// bright and cools fast (colour times (T / T0)³), as flames and embers do.
    pub temp: Option<[f32; 2]>,
    /// Media: share of its life from which a flame turns to smoke (0: never).
    pub to_smoke_at: f32,
    /// Media: how much light its smoke (soot) scatters.
    pub smoke_albedo: f32,
    /// Media: drinks light instead of glowing or scattering it (black fire, void smoke).
    pub absorbing: bool,
    /// Media: how much it bends what's behind it (heat haze). Not drawn yet.
    pub distortion: f32,
    /// On touching the floor: the ground field channel it paints (heat, char, wet, frost, crack,
    /// acid, corruption, glow). Not painted yet.
    pub paints: Option<String>,
    /// How much it paints.
    pub paint_amount: f32,
    /// Spin, radians per second (media sprites). Not drawn yet.
    pub spin: f32,
    /// How soft its edge is.
    pub softness: f32,
    /// Debris: its mesh (rock, shard, leaf).
    pub mesh: Option<String>,
    /// Follows orbit forces only.
    pub orbit: bool,
}

impl Default for Kind {
    fn default() -> Self {
        Kind {
            style: Style::Glow,
            drag: 0.5,
            gravity: 0.0,
            buoyancy: 0.0,
            curl: 0.0,
            curl_scale: 0.15,
            force_response: 1.0,
            restitution: -1.0,
            friction: 0.2,
            life: [1.0, 1.0],
            size: [0.05, 0.05],
            size_pow: 1.0,
            stretch: 0.0,
            emissive: 1.0,
            color: ["#ffffff".into(), "#ffffff".into()],
            alpha: [1.0, 0.0],
            fade_in: 0.05,
            fade_out: 0.3,
            density: 3.0,
            erosion: 0.5,
            light_response: 1.0,
            flicker: 0.0,
            morph: None,
            kill_on_collide: false,
            temp: None,
            to_smoke_at: 0.0,
            smoke_albedo: 0.12,
            absorbing: false,
            distortion: 0.0,
            paints: None,
            paint_amount: 0.3,
            spin: 0.0,
            softness: 1.0,
            mesh: None,
            orbit: false,
        }
    }
}

impl Kind {
    /// A media kind that names no emissive is lit, not glowing (unless it's a blackbody flame or
    /// absorbs).
    pub fn from_table(table: &toml::Table) -> Result<Kind, String> {
        let mut kind: Kind = toml::Value::Table(table.clone()).try_into().map_err(|e: toml::de::Error| e.to_string())?;
        if kind.style == Style::Media && !table.contains_key("emissive") && kind.temp.is_none() && !kind.absorbing {
            kind.emissive = 0.0;
        }
        for c in &kind.color {
            parse_color(c)?;
        }
        Ok(kind)
    }
}

/// `#rrggbb` (sRGB) to linear colour.
pub fn parse_color(text: &str) -> Result<LinearRgba, String> {
    Srgba::hex(text.trim_start_matches('#')).map(|c| Color::Srgba(c).to_linear()).map_err(|_| format!("`{text}` isn't a colour (write #rrggbb)"))
}

/// A registered kind, ready for the simulation.
#[derive(Clone, Debug)]
pub struct KindData {
    pub name: String,
    pub kind: Kind,
    pub colors: [LinearRgba; 2],
    pub morph: Option<u16>,
}

/// Where an emitter puts particles.
#[derive(Clone, Copy, Debug, PartialEq, Default, Reflect)]
pub enum Shape {
    /// Inside a ball.
    #[default]
    Sphere,
    /// On a ball's surface.
    Shell,
    /// On a flat disk (the floor's plane).
    Disk,
    /// On a flat ring.
    Ring,
    /// Along the line from `pos` to `end`.
    Line,
    /// Moving out in a cone around `axis`, `angle` radians wide.
    Cone,
}

/// Emits particles of one kind. Change its fields every frame (position, speed, radius), then
/// [`ParticlePool::burst`] or [`ParticlePool::rate`].
#[derive(Clone, Debug, Reflect)]
pub struct Emitter {
    pub kind: u16,
    pub shape: Shape,
    pub pos: Vec3,
    /// Every particle's starting velocity.
    pub vel: Vec3,
    pub radius: f32,
    /// Random speed added in every direction.
    pub spread: f32,
    /// Speed outwards from the shape's centre (60 to 100% of it, per particle).
    pub radial: f32,
    /// Line: the far end. Cone: the axis.
    pub end: Vec3,
    pub axis: Vec3,
    pub angle: f32,
    pub life_scale: f32,
    pub size_scale: f32,
    /// What's left of a rate between frames.
    carry: f32,
}

impl Emitter {
    pub fn new(kind: u16, shape: Shape, radius: f32, spread: f32, radial: f32) -> Self {
        Emitter { kind, shape, pos: Vec3::ZERO, vel: Vec3::ZERO, radius, spread, radial, end: Vec3::ZERO, axis: Vec3::Y, angle: 0.5, life_scale: 1.0, size_scale: 1.0, carry: 0.0 }
    }
}

/// A force particles respond to (by their kind's `force_response`).
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub enum Force {
    /// Pushes towards a velocity: `velocity * strength`, gusting by `gust`, reached at `grip` per second.
    Wind { velocity: Vec3, gust: f32, grip: f32 },
    /// A spinning column around `axis` from `pos`: `radius`, swirl `circulation`, `lift` up the
    /// middle, `inflow` towards it, `height` tall.
    Vortex { pos: Vec3, axis: Vec3, radius: f32, circulation: f32, lift: f32, inflow: f32, height: f32 },
    /// Pulls in towards `pos`: `strength / (r² + softening²)` within `reach`; inside `swallow` they die.
    Attract { pos: Vec3, strength: f32, softening: f32, swallow: f32, reach: f32 },
    /// Pushes out from `pos` on a shell `radius` across, `width` thick: a blast front.
    Shell { pos: Vec3, radius: f32, width: f32, strength: f32 },
    /// A Kepler disk round `axis` from `pos`: orbits at `sqrt(gm / r)` between `inner` and
    /// `outer`, flattened onto the disk, reached at `grip` per second; inside `inner` they die
    /// (accretion disks, black holes).
    Orbit { pos: Vec3, axis: Vec3, gm: f32, inner: f32, outer: f32, grip: f32 },
    /// A cone-shaped gust from `pos` along `dir`: towards `dir * speed` within `radius` of the
    /// axis and `length` along it, reached at `grip` per second, weaker towards its edge.
    Push { pos: Vec3, dir: Vec3, speed: f32, radius: f32, length: f32, grip: f32 },
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    kind: u16,
    size_scale: f32,
    seed: f32,
}

/// One particle as drawn this frame.
#[derive(Clone, Copy, Debug)]
pub struct Drawn {
    pub pos: Vec3,
    /// Glow: the streak's tail, as an offset from `pos`.
    pub tail: Vec3,
    pub size: f32,
    /// Glow: colour times brightness and opacity. Media: colour, opacity in `alpha`.
    pub color: LinearRgba,
    pub alpha: f32,
    pub emissive: f32,
    pub style: Style,
    pub seed: f32,
    pub density: f32,
    pub erosion: f32,
    pub light_response: f32,
    /// Media: how far a flame has turned to smoke (0..1); a glowing kind is never exactly 0.
    pub smoke: f32,
    /// Media: its soot's albedo.
    pub smoke_albedo: f32,
}

/// The pool every effect emits into.
#[derive(Resource)]
pub struct ParticlePool {
    kinds: Vec<KindData>,
    by_name: HashMap<String, u16>,
    particles: Vec<Particle>,
    /// The oldest slot, reused first when the pool is full.
    ring: usize,
    capacity: usize,
    rng: u32,
    time: f32,
    forces: Vec<Option<Force>>,
    /// The floor's height (particles that bounce, bounce off it).
    pub floor: f32,
    /// Particles simulated elsewhere (swarms), drawn with the pool's, by owner.
    external: Vec<(String, Vec<Drawn>)>,
}

impl Default for ParticlePool {
    fn default() -> Self {
        ParticlePool::with_capacity(32_768)
    }
}

impl ParticlePool {
    pub fn with_capacity(capacity: usize) -> Self {
        ParticlePool { kinds: Vec::new(), by_name: HashMap::new(), particles: Vec::with_capacity(4096), ring: 0, capacity, rng: 0x9e37_79b9, time: 0.0, forces: Vec::new(), floor: 0.0, external: Vec::new() }
    }

    /// Adds (or replaces) a kind by name; returns its number for emitters.
    pub fn register(&mut self, name: &str, kind: Kind) -> Result<u16, String> {
        let colors = [parse_color(&kind.color[0])?, parse_color(&kind.color[1])?];
        let data = KindData { name: name.to_string(), kind, colors, morph: None };
        let id = match self.by_name.get(name) {
            Some(&id) => {
                self.kinds[id as usize] = data;
                id
            }
            None => {
                let id = u16::try_from(self.kinds.len()).map_err(|_| "too many particle kinds".to_string())?;
                self.kinds.push(data);
                self.by_name.insert(name.to_string(), id);
                id
            }
        };
        // Morph targets may be registered later: resolved again on every registration.
        for i in 0..self.kinds.len() {
            let target = self.kinds[i].kind.morph.as_ref().and_then(|m| self.by_name.get(m).copied());
            self.kinds[i].morph = target;
        }
        Ok(id)
    }

    pub fn kind(&self, name: &str) -> Option<u16> {
        self.by_name.get(name).copied()
    }

    pub fn kind_data(&self, id: u16) -> Option<&KindData> {
        self.kinds.get(id as usize)
    }

    /// A kind to change in place (colours, temperatures): effects retint their kinds this way.
    pub fn kind_data_mut(&mut self, id: u16) -> Option<&mut KindData> {
        self.kinds.get_mut(id as usize)
    }

    /// Sets a kind's blackbody temperatures (kelvin, at birth and death), or none to use its
    /// colours (a spell's temperature setting).
    pub fn set_temp(&mut self, id: u16, temp: Option<[f32; 2]>) {
        if let Some(k) = self.kinds.get_mut(id as usize) {
            k.kind.temp = temp;
        }
    }

    /// Particles simulated elsewhere (a swarm's agents), drawn with the pool's from now on in
    /// place of what `owner` gave before. An empty list stops drawing them.
    pub fn set_external(&mut self, owner: &str, drawn: Vec<Drawn>) {
        match self.external.iter_mut().find(|(o, _)| o == owner) {
            Some((_, d)) => *d = drawn,
            None => self.external.push((owner.to_string(), drawn)),
        }
    }

    /// The list `owner` last gave (for refilling without allocating).
    pub fn take_external(&mut self, owner: &str) -> Vec<Drawn> {
        self.external.iter_mut().find(|(o, _)| o == owner).map(|(_, d)| std::mem::take(d)).unwrap_or_default()
    }

    /// Recolours a kind (a spell's preset or colour setting): its start and end colours.
    pub fn set_colors(&mut self, id: u16, start: LinearRgba, end: LinearRgba) {
        if let Some(k) = self.kinds.get_mut(id as usize) {
            k.colors = [start, end];
        }
    }

    /// Starts the random numbers again (pictures and playtests repeat exactly).
    pub fn reseed(&mut self, seed: u32) {
        self.rng = pcg(seed ^ 0x5bd1_e995);
    }

    /// Takes every particle away.
    pub fn clear(&mut self) {
        self.particles.clear();
        self.ring = 0;
    }

    pub fn alive(&self) -> usize {
        self.particles.len()
    }

    fn rand(&mut self) -> f32 {
        self.rng = pcg(self.rng);
        self.rng as f32 * (1.0 / 4_294_967_296.0)
    }

    fn in_sphere(&mut self) -> Vec3 {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let s = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(s * a.cos(), z, s * a.sin()) * self.rand().cbrt()
    }

    fn on_sphere(&mut self) -> Vec3 {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let s = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(s * a.cos(), z, s * a.sin())
    }

    /// Emits `count` particles now.
    pub fn burst(&mut self, emitter: &Emitter, count: f32) {
        let n = count.max(0.0).round() as usize;
        for _ in 0..n {
            self.emit_one(emitter);
        }
    }

    /// Emits at `per_second` over `dt` seconds (fractions carry over to the next frame).
    pub fn rate(&mut self, emitter: &mut Emitter, per_second: f32, dt: f32) {
        emitter.carry += per_second.max(0.0) * dt;
        let n = emitter.carry.floor();
        emitter.carry -= n;
        for _ in 0..n as usize {
            self.emit_one(emitter);
        }
    }

    fn emit_one(&mut self, e: &Emitter) {
        let Some(data) = self.kinds.get(e.kind as usize) else { return };
        let (life0, life1) = (data.kind.life[0], data.kind.life[1]);
        let (mut pos, radial) = match e.shape {
            Shape::Sphere => {
                let d = self.in_sphere();
                (e.pos + d * e.radius, (d + Vec3::splat(1e-5)).normalize())
            }
            Shape::Shell => {
                let d = self.on_sphere();
                (e.pos + d * e.radius, d)
            }
            Shape::Disk | Shape::Ring => {
                let a = self.rand() * std::f32::consts::TAU;
                let r = if e.shape == Shape::Disk { self.rand().sqrt() } else { 1.0 };
                let dir = Vec3::new(a.cos(), 0.0, a.sin());
                (e.pos + dir * r * e.radius, dir)
            }
            Shape::Line => {
                let t = self.rand();
                let d = self.in_sphere();
                (e.pos.lerp(e.end, t) + d * e.radius, (d + Vec3::splat(1e-5)).normalize())
            }
            Shape::Cone => {
                let d = self.in_sphere();
                let axis = e.axis.normalize_or(Vec3::Y);
                let ct = 1.0 + (e.angle.cos() - 1.0) * self.rand();
                let st = (1.0 - ct * ct).max(0.0).sqrt();
                let ph = self.rand() * std::f32::consts::TAU;
                let t = if axis.y.abs() < 0.99 { axis.cross(Vec3::Y).normalize() } else { Vec3::X };
                let b = t.cross(axis);
                (e.pos + d * e.radius, t * st * ph.cos() + b * st * ph.sin() + axis * ct)
            }
        };
        let jitter = self.in_sphere() * e.spread;
        let speed = e.radial * (0.6 + 0.4 * self.rand());
        let vel = e.vel + jitter + radial * speed;
        let life = (life0 + (life1 - life0) * self.rand()) * e.life_scale;
        let seed = self.rand() * 1000.0;
        if pos.y.is_nan() {
            pos = e.pos;
        }
        let p = Particle { pos, vel, age: 0.0, life: life.max(1e-3), kind: e.kind, size_scale: e.size_scale, seed };
        if self.particles.len() < self.capacity {
            self.particles.push(p);
        } else {
            // Full: the oldest go first.
            self.particles[self.ring] = p;
            self.ring = (self.ring + 1) % self.capacity;
        }
    }

    /// Adds a force; returns its slot for [`ParticlePool::set_force`] and [`ParticlePool::remove_force`].
    pub fn add_force(&mut self, force: Force) -> usize {
        if let Some(i) = self.forces.iter().position(Option::is_none) {
            self.forces[i] = Some(force);
            i
        } else {
            self.forces.push(Some(force));
            self.forces.len() - 1
        }
    }

    pub fn set_force(&mut self, slot: usize, force: Force) {
        if let Some(f) = self.forces.get_mut(slot) {
            *f = Some(force);
        }
    }

    pub fn remove_force(&mut self, slot: usize) {
        if let Some(f) = self.forces.get_mut(slot) {
            *f = None;
        }
    }

    /// The forces' acceleration at `p` for velocity `v` (before a kind's response); sets `kill`
    /// where an attractor swallows. Gas-grid fluids feel the same field.
    pub fn force_accel(&self, p: Vec3, v: Vec3, kill: &mut bool) -> Vec3 {
        let mut acc = Vec3::ZERO;
        for force in self.forces.iter().flatten() {
            match *force {
                Force::Wind { velocity, gust, grip } => {
                    let g = 1.0 + gust * (self.time * 1.7 + p.dot(Vec3::new(0.13, 0.05, 0.11))).sin() * (self.time * 0.53 + p.x * 0.07).sin();
                    acc += (velocity * g - v) * grip;
                }
                Force::Vortex { pos, axis, radius, circulation, lift, inflow, height } => {
                    let d = p - pos;
                    let h = d.dot(axis);
                    let radial = d - axis * h;
                    let r = radial.length();
                    if h > -0.5 && h < height && r < radius * 6.0 {
                        let er = radial / r.max(1e-3);
                        let et = axis.cross(er);
                        let tau = std::f32::consts::TAU;
                        let vt = if r < radius { circulation / tau * r / (radius * radius) } else { circulation / (tau * r) };
                        let up = lift * (-r * r / (radius * radius * 2.0)).exp();
                        let pull = inflow * smoothstep(radius * 6.0, radius, r) * (1.0 - smoothstep(0.0, 2.0, h) * 0.6);
                        let target = et * vt + axis * up - er * pull;
                        acc += (target - v) * 3.0 * smoothstep(radius * 6.0, radius * 3.0, r);
                    }
                }
                Force::Attract { pos, strength, softening, swallow, reach } => {
                    let d = p - pos;
                    let r2 = d.length_squared();
                    if r2 < reach * reach {
                        acc -= d.normalize_or_zero() * strength / (r2 + softening * softening);
                        if r2 < swallow * swallow {
                            *kill = true;
                        }
                    }
                }
                Force::Shell { pos, radius, width, strength } => {
                    let d = p - pos;
                    let r = d.length();
                    let shell = 1.0 - ((r - radius).abs() / width.max(1e-3)).clamp(0.0, 1.0);
                    acc += d / r.max(1e-3) * strength * shell;
                }
                Force::Orbit { pos, axis, gm, inner, outer, grip } => {
                    let d = p - pos;
                    let h = d.dot(axis);
                    let radial = d - axis * h;
                    let r = radial.length();
                    if r > inner * 0.5 && r < outer {
                        let et = axis.cross(radial / r);
                        let target = et * (gm / r).sqrt() - axis * h * 4.0;
                        acc += (target - v) * grip;
                    }
                    if r < inner && h.abs() <= 0.5 {
                        *kill = true;
                    }
                }
                Force::Push { pos, dir, speed, radius, length, grip } => {
                    let d = p - pos;
                    let along = d.dot(dir);
                    let off = (d - dir * along).length();
                    if along > -0.5 && along < length && off < radius {
                        acc += (dir * speed - v) * grip * (1.0 - off / radius);
                    }
                }
            }
        }
        acc
    }

    /// Moves every particle on by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        self.time += dt;
        let time = self.time;
        let floor = self.floor;
        let mut particles = std::mem::take(&mut self.particles);
        for p in particles.iter_mut() {
            let data = &self.kinds[p.kind as usize];
            let k = &data.kind;
            p.age += dt;
            let t = (p.age / p.life).min(1.0);
            let mut kill = false;
            let mut acc = Vec3::new(0.0, k.buoyancy * (1.0 - 0.6 * t) - k.gravity, 0.0);
            if k.curl != 0.0 {
                acc += curl3(p.pos * k.curl_scale + Vec3::new(0.0, time * 0.05, 0.0) + Vec3::splat(p.seed * 0.01)) * k.curl;
            }
            if k.force_response != 0.0 {
                acc += self.force_accel(p.pos, p.vel, &mut kill) * k.force_response;
            }
            p.vel += acc * dt;
            p.vel *= (-k.drag * dt).exp();
            let mut next = p.pos + p.vel * dt;
            if k.restitution >= 0.0 {
                let size = (k.size[0] + (k.size[1] - k.size[0]) * t) * p.size_scale;
                let radius = (size * 0.5).max(0.01);
                let d = next.y - floor;
                if d < radius {
                    next.y += radius - d;
                    if p.vel.y < 0.0 {
                        let vn = p.vel.y;
                        let mut vt = p.vel;
                        vt.y = 0.0;
                        p.vel = vt * (1.0 - k.friction);
                        p.vel.y = -vn * k.restitution;
                    }
                    if k.kill_on_collide {
                        kill = true;
                    }
                    if let Some(target) = data.morph {
                        let m = &self.kinds[target as usize].kind;
                        p.kind = target;
                        p.age = 0.0;
                        p.life = (m.life[0] + (m.life[1] - m.life[0]) * urand((p.seed * 3.7) as u32)).max(1e-3);
                    }
                }
            }
            p.pos = next;
            if kill {
                p.age = p.life;
            }
        }
        particles.retain(|p| p.age < p.life);
        self.ring = self.ring.min(particles.len().saturating_sub(1));
        self.particles = particles;
    }

    /// What to draw this frame.
    pub fn drawn(&self, out: &mut Vec<Drawn>) {
        out.clear();
        for (_, d) in &self.external {
            out.extend_from_slice(d);
        }
        for p in &self.particles {
            let data = &self.kinds[p.kind as usize];
            let k = &data.kind;
            if k.style == Style::Debris {
                // Drawn as lit meshes (`debris`), not as sprites.
                continue;
            }
            let t = (p.age / p.life).clamp(0.0, 1.0);
            let size = (k.size[0] + (k.size[1] - k.size[0]) * t.powf(k.size_pow)) * p.size_scale;
            let fade = smoothstep(0.0, k.fade_in.max(1e-3), t) * (1.0 - smoothstep(1.0 - k.fade_out.max(1e-3), 1.0, t));
            let mut alpha = (k.alpha[0] + (k.alpha[1] - k.alpha[0]) * t) * fade;
            if k.flicker > 0.0 {
                let ph = p.age * 40.0 + p.seed;
                alpha *= 1.0 - k.flicker * (0.5 + 0.5 * ph.sin() * (ph * 0.37 + 1.3).sin());
            }
            let color = match k.temp {
                Some([t0, t1]) => {
                    let temp = t0 + (t1 - t0) * t;
                    let c = super::bake::blackbody(temp);
                    let k3 = (temp / t0.max(1.0)).powi(3);
                    LinearRgba::new(c.red * k3, c.green * k3, c.blue * k3, 1.0)
                }
                None => {
                    let (c0, c1) = (data.colors[0], data.colors[1]);
                    LinearRgba::new(c0.red + (c1.red - c0.red) * t, c0.green + (c1.green - c0.green) * t, c0.blue + (c1.blue - c0.blue) * t, 1.0)
                }
            };
            // Flames turn to smoke: their glow fades and their soot starts to hide what's behind.
            let smoke = if k.absorbing {
                1.0
            } else if k.to_smoke_at > 0.0 {
                smoothstep(k.to_smoke_at, (k.to_smoke_at + 0.25).min(1.0), t)
            } else {
                0.0
            };
            let emissive = if k.absorbing { 0.0 } else { k.emissive * (1.0 - smoke) };
            out.push(Drawn {
                pos: p.pos,
                tail: -p.vel * k.stretch,
                size,
                color,
                alpha: alpha.max(0.0),
                emissive,
                style: k.style,
                seed: p.seed,
                density: k.density,
                // Erosion grows with age, as the original's (a puff is whole at birth).
                erosion: k.erosion * t,
                light_response: k.light_response,
                smoke: if k.style == Style::Media && k.emissive > 0.0 && !k.absorbing { smoke.max(1e-4) } else { 0.0 },
                smoke_albedo: k.smoke_albedo,
            });
        }
    }

    /// The debris particles (style `debris`), for drawing them as meshes.
    pub fn debris(&self, out: &mut Vec<DebrisParticle>) {
        out.clear();
        for p in &self.particles {
            if self.kinds[p.kind as usize].kind.style == Style::Debris {
                out.push(DebrisParticle { pos: p.pos, vel: p.vel, age: p.age, life: p.life, kind: p.kind, size_scale: p.size_scale, seed: p.seed });
            }
        }
    }
}

/// One debris particle, as [`ParticlePool::debris`] gives it.
#[derive(Clone, Copy, Debug)]
pub struct DebrisParticle {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    pub life: f32,
    pub kind: u16,
    pub size_scale: f32,
    pub seed: f32,
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spark() -> Kind {
        Kind { gravity: 9.8, restitution: 0.4, friction: 0.35, life: [0.5, 0.5], size: [0.02, 0.01], ..Kind::default() }
    }

    #[test]
    fn particles_bounce_and_die_on_time() {
        let mut pool = ParticlePool::default();
        let id = pool.register("spark", spark()).unwrap();
        let mut e = Emitter::new(id, Shape::Sphere, 0.0, 0.0, 0.0);
        e.pos = Vec3::new(0.0, 0.3, 0.0);
        e.vel = Vec3::new(1.0, 0.0, 0.0);
        pool.burst(&e, 10.0);
        assert_eq!(pool.alive(), 10);
        for _ in 0..20 {
            pool.step(1.0 / 60.0);
        }
        let mut out = Vec::new();
        pool.drawn(&mut out);
        assert!(out.iter().all(|d| d.pos.y >= 0.0), "they bounce off the floor");
        for _ in 0..20 {
            pool.step(1.0 / 60.0);
        }
        assert_eq!(pool.alive(), 0, "half a second of life");
    }

    #[test]
    fn the_same_seed_gives_the_same_particles() {
        let run = || {
            let mut pool = ParticlePool::default();
            pool.reseed(7);
            let id = pool.register("smoke", Kind { style: Style::Media, curl: 1.0, buoyancy: 0.9, life: [2.0, 3.0], ..Kind::default() }).unwrap();
            let mut e = Emitter::new(id, Shape::Disk, 1.0, 0.4, 0.5);
            for _ in 0..30 {
                pool.rate(&mut e, 100.0, 1.0 / 60.0);
                pool.step(1.0 / 60.0);
            }
            let mut out = Vec::new();
            pool.drawn(&mut out);
            out.iter().map(|d| d.pos).collect::<Vec<_>>()
        };
        let (a, b) = (run(), run());
        assert_eq!(a.len(), 50);
        assert_eq!(a, b);
    }

    #[test]
    fn kinds_read_from_files_and_morph() {
        let table: toml::Table = "style = \"media\"\ncolor = [\"#3a3d45\", \"#26282e\"]\nlife = [1.1, 2.4]".parse().unwrap();
        let smoke = Kind::from_table(&table).unwrap();
        assert_eq!(smoke.emissive, 0.0, "media without emissive is lit");
        assert!(Kind::from_table(&"colour = 1".parse().unwrap()).is_err(), "unknown keys are refused");
        let mut pool = ParticlePool::default();
        let ember = pool.register("ember", Kind { gravity: 9.8, restitution: 0.3, morph: Some("smoulder".into()), life: [5.0, 5.0], ..Kind::default() }).unwrap();
        let smoulder = pool.register("smoulder", Kind { life: [9.0, 9.0], ..Kind::default() }).unwrap();
        assert_eq!(pool.kind_data(ember).unwrap().morph, Some(smoulder));
        let mut e = Emitter::new(ember, Shape::Sphere, 0.0, 0.0, 0.0);
        e.pos = Vec3::new(0.0, 0.2, 0.0);
        pool.burst(&e, 1.0);
        for _ in 0..60 {
            pool.step(1.0 / 60.0);
        }
        assert_eq!(pool.particles[0].kind, smoulder);
    }

    #[test]
    fn a_push_carries_particles_along_its_cone_and_an_orbit_swirls_them() {
        let mut pool = ParticlePool::default();
        let kind = pool.register("t.p", Kind { drag: 0.0, gravity: 0.0, restitution: -1.0, life: [5.0, 5.0], ..Kind::default() }).unwrap();
        pool.add_force(Force::Push { pos: Vec3::ZERO, dir: Vec3::X, speed: 6.0, radius: 1.0, length: 10.0, grip: 4.0 });
        let mut e = Emitter::new(kind, Shape::Sphere, 0.01, 0.0, 0.0);
        e.pos = Vec3::new(0.5, 0.3, 0.0);
        pool.reseed(1);
        pool.burst(&e, 1.0);
        for _ in 0..30 {
            pool.step(1.0 / 60.0);
        }
        let mut drawn = Vec::new();
        pool.drawn(&mut drawn);
        assert!(drawn[0].pos.x > 0.9, "pushed along x: {:?}", drawn[0].pos);
        let mut orbit = ParticlePool::default();
        let kind = orbit.register("t.o", Kind { drag: 0.0, gravity: 0.0, restitution: -1.0, life: [5.0, 5.0], ..Kind::default() }).unwrap();
        orbit.add_force(Force::Orbit { pos: Vec3::ZERO, axis: Vec3::Y, gm: 4.0, inner: 0.2, outer: 5.0, grip: 6.0 });
        let mut e = Emitter::new(kind, Shape::Sphere, 0.01, 0.0, 0.0);
        e.pos = Vec3::new(2.0, 0.0, 0.0);
        orbit.reseed(1);
        orbit.burst(&e, 1.0);
        for _ in 0..30 {
            orbit.step(1.0 / 60.0);
        }
        orbit.drawn(&mut drawn);
        assert!(drawn[0].pos.z.abs() > 0.2, "swirled round y: {:?}", drawn[0].pos);
    }

    #[test]
    fn an_attractor_pulls_in_and_swallows() {
        let mut pool = ParticlePool::default();
        let id = pool.register("mote", Kind { drag: 1.2, life: [5.0, 5.0], ..Kind::default() }).unwrap();
        pool.add_force(Force::Attract { pos: Vec3::ZERO, strength: 30.0, softening: 0.6, swallow: 0.12, reach: 3.5 });
        let mut e = Emitter::new(id, Shape::Shell, 2.0, 0.0, 0.0);
        e.pos = Vec3::ZERO;
        pool.burst(&e, 20.0);
        for _ in 0..240 {
            pool.step(1.0 / 60.0);
        }
        assert!(pool.alive() < 20, "some reached the centre and were swallowed");
    }
}
