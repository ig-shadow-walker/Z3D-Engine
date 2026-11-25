//! The effect file (`.fx.toml` in assets/): how particles are emitted, move, change over their
//! lives and look. Every key is optional; `preset = "fire"` starts from a starter effect.
//!
//! ```toml
//! preset = "fire"              # start from: fire, smoke, sparks, explosion, dust, rain, snow, magic, hit
//! gpu = false                  # true: computed on the GPU (millions; fewer features, see below)
//! space = "world"              # "world": particles stay where they're born; "local": they move with the entity
//! duration = 0                 # seconds it emits (0: for ever); looping = true starts it again
//! looping = true
//! delay = 0                    # seconds before it starts
//! prewarm = false              # start as if it had been running a while
//! max = 500                    # the most alive at once (default: enough for rate × lifetime + bursts)
//! dimensions = 3               # 2 or 3 (default: 2 in games with only 2D cameras)
//!
//! [emit]
//! rate = 40                    # particles per second
//! bursts = [{ at = 0.0, count = 30, every = 2.0 }]   # `every`: again every so many seconds
//! shape = "cone"               # point, sphere, hemisphere, cone, box, circle, line, mesh
//! radius = 0.2                 # sphere, hemisphere, cone, circle
//! angle = 25                   # cone: degrees from its axis (+Y)
//! size = [1, 1, 1]             # box
//! length = 1                   # line (along X)
//! surface = false              # sphere, hemisphere, circle: from the edge only
//! mesh = "models/rock.glb#Mesh0/Primitive0"   # shape = "mesh": from the mesh's surface
//! direction = [0, 1, 0]        # point, box, circle, line, mesh: which way they go
//! spread = 0                   # degrees around `direction`
//!
//! [start]                      # each a number, or [min, max] for a random one between
//! speed = [1, 2]
//! lifetime = [1, 1.5]
//! size = [0.2, 0.3]
//! rotation = [0, 360]          # degrees
//! spin = [-90, 90]             # degrees per second
//! color = "#ffffff"            # or ["#ff8800", "#ffcc00"]: a random one between
//! inherit = 0                  # how much of the entity's own movement they keep
//!
//! [forces]
//! gravity = [0, -9.81, 0]
//! drag = 0.5                   # slowing, per second
//! wind = [1, 0, 0]
//! turbulence = { strength = 1.0, scale = 1.0, speed = 0.5 }
//! attractors = [{ at = [0, 1, 0], strength = 5, radius = 3 }]   # pull towards (negative: push)
//!
//! [over_life]                  # values spread evenly from birth to death, or [[0.0, 1], [0.3, 2], [1.0, 0]]
//! size = [1, 1.5, 0]           # times the start size
//! color = ["#ffffff", "#ffffff00"]   # times the start colour (alpha fades)
//!
//! [look]
//! texture = "circle"           # circle, spark, square, smoke, ring, star, or an image file
//! frames = [4, 4]              # a flipbook: columns and rows in the image
//! fps = 0                      # flipbook speed (0: once through over each particle's life)
//! random_frame = false         # each particle on a frame of its own
//! blend = "add"                # "add" (glows) or "alpha"
//! glow = 1.0                   # brightness (above 1 blooms, with bloom on)
//! facing = "camera"            # camera, velocity (stretched along their motion), up (flat), mesh
//! stretch = 0.1                # facing = "velocity": length per unit of speed
//! mesh = "models/shard.glb#Mesh0/Primitive0"   # facing = "mesh"
//! soft = 0.3                   # fade where they meet surfaces, over this distance (3D)
//!
//! [collide]                    # CPU effects
//! plane = 0.0                  # a floor at this height
//! physics = true               # the physics world's colliders
//! bounce = 0.3
//! friction = 0.2
//! die = false                  # gone when they hit
//!
//! [trail]                      # CPU effects: a ribbon behind each particle
//! length = 0.3                 # seconds of path
//! width = 0.5                  # times the particle's size
//!
//! [[sub]]                      # CPU effects: another effect where particles are born, die or hit
//! on = "death"                 # birth, death, collide
//! effect = "fx/sparks.fx.toml"
//! count = 5
//! ```
//!
//! Sizes, speeds and forces are in the entity's units: a scaled entity scales its effect (a 2D
//! game in pixels can use the starter effects, made in metres, at `scale` 100).
//!
//! GPU effects work out every particle from its birth time on the graphics card, so they cost
//! the CPU nothing: they have emission, shapes (but mesh), start values, gravity, drag, wind,
//! turbulence, over-life curves and every look but meshes; they're in local space. Collisions,
//! attractors, trails, sub-effects, mesh shapes and particles, world space and `inherit` need
//! CPU effects.

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::color::Mix;
use bevy::prelude::*;

#[derive(Asset, TypePath, Debug, Clone)]
pub struct EffectFile {
    pub def: EffectDef,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectDef {
    pub gpu: bool,
    pub world_space: bool,
    pub duration: f32,
    pub looping: bool,
    pub delay: f32,
    pub prewarm: bool,
    pub max: Option<u32>,
    pub dimensions: Option<u8>,
    pub rate: f32,
    pub bursts: Vec<Burst>,
    pub shape: Shape,
    pub direction: Vec3,
    pub spread: f32,
    pub speed: Range,
    pub lifetime: Range,
    pub size: Range,
    pub rotation: Range,
    pub spin: Range,
    pub color: (LinearRgba, LinearRgba),
    pub inherit: f32,
    pub gravity: Vec3,
    pub drag: f32,
    pub wind: Vec3,
    pub turbulence: Option<Turbulence>,
    pub attractors: Vec<Attractor>,
    pub size_curve: Vec<(f32, f32)>,
    pub color_curve: Vec<(f32, LinearRgba)>,
    pub look: Look,
    pub collide: Option<Collide>,
    pub trail: Option<Trail>,
    pub subs: Vec<Sub>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range(pub f32, pub f32);

impl Range {
    pub fn at(&self, t: f32) -> f32 {
        self.0 + (self.1 - self.0) * t
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burst {
    pub at: f32,
    pub count: u32,
    /// Again every so many seconds (0: once).
    pub every: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Point,
    Sphere { radius: f32, surface: bool },
    Hemisphere { radius: f32, surface: bool },
    Cone { radius: f32, angle: f32 },
    Box { size: Vec3 },
    Circle { radius: f32, surface: bool },
    Line { length: f32 },
    Mesh { file: String },
}

impl Shape {
    pub fn key(&self) -> u32 {
        match self {
            Shape::Point => 0,
            Shape::Sphere { .. } => 1,
            Shape::Hemisphere { .. } => 2,
            Shape::Cone { .. } => 3,
            Shape::Box { .. } => 4,
            Shape::Circle { .. } => 5,
            Shape::Line { .. } => 6,
            Shape::Mesh { .. } => 7,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turbulence {
    pub strength: f32,
    pub scale: f32,
    pub speed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attractor {
    pub at: Vec3,
    pub strength: f32,
    pub radius: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Texture {
    Circle,
    Spark,
    Square,
    Smoke,
    Ring,
    Star,
    File(String),
}

impl Texture {
    pub fn key(&self) -> u32 {
        match self {
            Texture::Circle => 0,
            Texture::Spark => 1,
            Texture::Square => 2,
            Texture::Smoke => 3,
            Texture::Ring => 4,
            Texture::Star => 5,
            Texture::File(_) => 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facing {
    Camera,
    Velocity,
    Up,
    Mesh,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub texture: Texture,
    pub frames: UVec2,
    pub fps: f32,
    pub random_frame: bool,
    pub additive: bool,
    pub glow: f32,
    pub facing: Facing,
    pub stretch: f32,
    pub mesh: Option<String>,
    pub soft: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collide {
    pub plane: Option<f32>,
    pub physics: bool,
    pub bounce: f32,
    pub friction: f32,
    pub die: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trail {
    pub length: f32,
    pub width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubOn {
    Birth,
    Death,
    Collide,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sub {
    pub on: SubOn,
    pub effect: String,
    pub count: u32,
    /// The sub-effect, read with the file.
    pub def: Option<Box<EffectDef>>,
}

/// The starter effects (in z3d_presets, so `z3d fx copy` has them too).
pub use z3d_presets::PARTICLE_PRESETS as PRESETS;

pub fn preset(name: &str) -> Option<&'static str> {
    PRESETS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// Deep-merges `over` onto `base`.
fn merge(base: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

impl EffectDef {
    /// The text of an effect file (with its preset, if it names one) as a table.
    pub fn table(text: &str) -> Result<toml::Table, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let Some(name) = table.get("preset") else { return Ok(table) };
        let name = name.as_str().ok_or("preset is a starter effect's name")?;
        let base = preset(name).ok_or_else(|| format!("preset `{name}` isn't a starter effect; they're {}", PRESETS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")))?;
        let mut merged: toml::Table = base.parse().expect("the presets are valid");
        merge(&mut merged, &table);
        Ok(merged)
    }

    pub fn parse(text: &str) -> Result<EffectDef, String> {
        EffectDef::from_table(&EffectDef::table(text)?)
    }

    pub fn from_table(t: &toml::Table) -> Result<EffectDef, String> {
        const TOP: &[&str] = &["preset", "gpu", "space", "duration", "looping", "delay", "prewarm", "max", "dimensions", "emit", "start", "forces", "over_life", "look", "collide", "trail", "sub"];
        unknown(t, TOP, "an effect file")?;
        let empty = toml::Table::new();
        let section = |name: &str| -> Result<&toml::Table, String> {
            match t.get(name) {
                None => Ok(&empty),
                Some(v) => v.as_table().ok_or(format!("[{name}] is a table")),
            }
        };
        let emit = section("emit")?;
        unknown(emit, &["rate", "bursts", "shape", "radius", "angle", "size", "length", "surface", "mesh", "direction", "spread"], "[emit]")?;
        let start = section("start")?;
        unknown(start, &["speed", "lifetime", "size", "rotation", "spin", "color", "inherit"], "[start]")?;
        let forces = section("forces")?;
        unknown(forces, &["gravity", "drag", "wind", "turbulence", "attractors"], "[forces]")?;
        let life = section("over_life")?;
        unknown(life, &["size", "color"], "[over_life]")?;
        let look = section("look")?;
        unknown(look, &["texture", "frames", "fps", "random_frame", "blend", "glow", "facing", "stretch", "mesh", "soft"], "[look]")?;

        let num = |table: &toml::Table, key: &str, default: f32, place: &str| -> Result<f32, String> {
            match table.get(key) {
                None => Ok(default),
                Some(v) => number(v).ok_or(format!("{place} {key} is a number")),
            }
        };
        let flag = |table: &toml::Table, key: &str, default: bool, place: &str| -> Result<bool, String> {
            match table.get(key) {
                None => Ok(default),
                Some(v) => v.as_bool().ok_or(format!("{place} {key} is true or false")),
            }
        };
        let range = |table: &toml::Table, key: &str, default: Range| -> Result<Range, String> {
            match table.get(key) {
                None => Ok(default),
                Some(v) => {
                    if let Some(n) = number(v) {
                        return Ok(Range(n, n));
                    }
                    let list = v.as_array().filter(|l| l.len() == 2).ok_or(format!("[start] {key} is a number or [min, max]"))?;
                    match (number(&list[0]), number(&list[1])) {
                        (Some(a), Some(b)) => Ok(Range(a, b)),
                        _ => Err(format!("[start] {key} is a number or [min, max]")),
                    }
                }
            }
        };
        let vector = |table: &toml::Table, key: &str, default: Vec3, place: &str| -> Result<Vec3, String> {
            match table.get(key) {
                None => Ok(default),
                Some(v) => vec3(v).ok_or(format!("{place} {key} is [x, y, z]")),
            }
        };

        let shape = match emit.get("shape").map(|v| v.as_str().ok_or("[emit] shape is a name")).transpose()?.unwrap_or("point") {
            "point" => Shape::Point,
            "sphere" => Shape::Sphere { radius: num(emit, "radius", 0.5, "[emit]")?, surface: flag(emit, "surface", false, "[emit]")? },
            "hemisphere" => Shape::Hemisphere { radius: num(emit, "radius", 0.5, "[emit]")?, surface: flag(emit, "surface", false, "[emit]")? },
            "cone" => Shape::Cone { radius: num(emit, "radius", 0.0, "[emit]")?, angle: num(emit, "angle", 25.0, "[emit]")? },
            "box" => Shape::Box { size: vector(emit, "size", Vec3::ONE, "[emit]")? },
            "circle" => Shape::Circle { radius: num(emit, "radius", 0.5, "[emit]")?, surface: flag(emit, "surface", false, "[emit]")? },
            "line" => Shape::Line { length: num(emit, "length", 1.0, "[emit]")? },
            "mesh" => Shape::Mesh { file: emit.get("mesh").and_then(|v| v.as_str()).ok_or("[emit] shape = \"mesh\" needs mesh = \"models/x.glb#Mesh0/Primitive0\"")?.to_string() },
            other => return Err(format!("[emit] shape `{other}` isn't one: point, sphere, hemisphere, cone, box, circle, line or mesh")),
        };
        let mut bursts = Vec::new();
        if let Some(list) = emit.get("bursts") {
            for b in list.as_array().ok_or("[emit] bursts is a list: [{ at = 0, count = 10 }]")? {
                let b = b.as_table().ok_or("[emit] each burst is { at, count, every }")?;
                unknown(b, &["at", "count", "every"], "a burst")?;
                let count = b.get("count").and_then(|c| c.as_integer()).filter(|c| *c >= 0).ok_or("a burst needs count = a whole number")? as u32;
                bursts.push(Burst { at: num(b, "at", 0.0, "a burst")?, count, every: num(b, "every", 0.0, "a burst")? });
            }
        }
        let point_spread = if matches!(shape, Shape::Point) { 180.0 } else { 0.0 };
        let start_color = match start.get("color") {
            None => (LinearRgba::WHITE, LinearRgba::WHITE),
            Some(toml::Value::Array(l)) if l.len() == 2 => (color(&l[0])?, color(&l[1])?),
            Some(v) => {
                let c = color(v)?;
                (c, c)
            }
        };
        let turbulence = match forces.get("turbulence") {
            None => None,
            Some(v) => {
                let tt = v.as_table().ok_or("[forces] turbulence = { strength, scale, speed }")?;
                unknown(tt, &["strength", "scale", "speed"], "turbulence")?;
                Some(Turbulence { strength: num(tt, "strength", 1.0, "turbulence")?, scale: num(tt, "scale", 1.0, "turbulence")?, speed: num(tt, "speed", 0.5, "turbulence")? })
            }
        };
        let mut attractors = Vec::new();
        if let Some(list) = forces.get("attractors") {
            for a in list.as_array().ok_or("[forces] attractors is a list")? {
                let a = a.as_table().ok_or("[forces] each attractor is { at, strength, radius }")?;
                unknown(a, &["at", "strength", "radius"], "an attractor")?;
                attractors.push(Attractor { at: vector(a, "at", Vec3::ZERO, "an attractor")?, strength: num(a, "strength", 1.0, "an attractor")?, radius: num(a, "radius", 1.0, "an attractor")? });
            }
        }
        let size_curve = match life.get("size") {
            None => vec![(0.0, 1.0), (1.0, 1.0)],
            Some(v) => keys(v, "[over_life] size", |v| number(v).ok_or_else(|| "a number".to_string()))?,
        };
        let color_curve = match life.get("color") {
            None => vec![(0.0, LinearRgba::WHITE), (1.0, LinearRgba::WHITE)],
            Some(v) => keys(v, "[over_life] color", color)?,
        };
        let texture = match look.get("texture").map(|v| v.as_str().ok_or("[look] texture is a name or an image file")).transpose()?.unwrap_or("circle") {
            "circle" => Texture::Circle,
            "spark" => Texture::Spark,
            "square" => Texture::Square,
            "smoke" => Texture::Smoke,
            "ring" => Texture::Ring,
            "star" => Texture::Star,
            file if file.contains('.') => Texture::File(file.to_string()),
            other => return Err(format!("[look] texture `{other}` isn't one: circle, spark, square, smoke, ring, star, or an image file")),
        };
        let frames = match look.get("frames") {
            None => UVec2::ONE,
            Some(v) => {
                let l = v.as_array().filter(|l| l.len() == 2).ok_or("[look] frames = [columns, rows]")?;
                let n = |v: &toml::Value| v.as_integer().filter(|i| *i > 0).map(|i| i as u32).ok_or("[look] frames = [columns, rows]");
                UVec2::new(n(&l[0])?, n(&l[1])?)
            }
        };
        let facing = match look.get("facing").and_then(|v| v.as_str()).unwrap_or("camera") {
            "camera" => Facing::Camera,
            "velocity" => Facing::Velocity,
            "up" => Facing::Up,
            "mesh" => Facing::Mesh,
            other => return Err(format!("[look] facing `{other}` isn't one: camera, velocity, up or mesh")),
        };
        let additive = match look.get("blend").and_then(|v| v.as_str()).unwrap_or("add") {
            "add" => true,
            "alpha" => false,
            other => return Err(format!("[look] blend `{other}` isn't one: add or alpha")),
        };
        let mesh = look.get("mesh").and_then(|v| v.as_str()).map(String::from);
        if facing == Facing::Mesh && mesh.is_none() {
            return Err("[look] facing = \"mesh\" needs mesh = \"models/x.glb#Mesh0/Primitive0\"".into());
        }
        let look = Look {
            texture,
            frames,
            fps: num(look, "fps", 0.0, "[look]")?,
            random_frame: flag(look, "random_frame", false, "[look]")?,
            additive,
            glow: num(look, "glow", 1.0, "[look]")?,
            facing,
            stretch: num(look, "stretch", 0.1, "[look]")?,
            mesh,
            soft: num(look, "soft", 0.0, "[look]")?,
        };
        let collide = match t.get("collide") {
            None => None,
            Some(v) => {
                let c = v.as_table().ok_or("[collide] is a table")?;
                unknown(c, &["plane", "physics", "bounce", "friction", "die"], "[collide]")?;
                Some(Collide {
                    plane: c.get("plane").map(|p| number(p).ok_or("[collide] plane is a height")).transpose()?,
                    physics: flag(c, "physics", false, "[collide]")?,
                    bounce: num(c, "bounce", 0.3, "[collide]")?,
                    friction: num(c, "friction", 0.2, "[collide]")?,
                    die: flag(c, "die", false, "[collide]")?,
                })
            }
        };
        let trail = match t.get("trail") {
            None => None,
            Some(v) => {
                let tr = v.as_table().ok_or("[trail] is a table")?;
                unknown(tr, &["length", "width"], "[trail]")?;
                Some(Trail { length: num(tr, "length", 0.3, "[trail]")?.max(0.01), width: num(tr, "width", 0.5, "[trail]")? })
            }
        };
        let mut subs = Vec::new();
        if let Some(list) = t.get("sub") {
            for s in list.as_array().ok_or("[[sub]] tables")? {
                let s = s.as_table().ok_or("[[sub]] is a table")?;
                unknown(s, &["on", "effect", "count"], "[[sub]]")?;
                let on = match s.get("on").and_then(|v| v.as_str()).unwrap_or("death") {
                    "birth" => SubOn::Birth,
                    "death" => SubOn::Death,
                    "collide" => SubOn::Collide,
                    other => return Err(format!("[[sub]] on `{other}` isn't one: birth, death or collide")),
                };
                let effect = s.get("effect").and_then(|v| v.as_str()).ok_or("[[sub]] needs effect = \"fx/x.fx.toml\" (or \"preset:sparks\")")?.to_string();
                let count = s.get("count").map(|c| c.as_integer().filter(|c| *c > 0).map(|c| c as u32).ok_or("[[sub]] count is a whole number")).transpose()?.unwrap_or(5);
                subs.push(Sub { on, effect, count, def: None });
            }
        }
        let space = match t.get("space").and_then(|v| v.as_str()).unwrap_or("world") {
            "world" => true,
            "local" => false,
            other => return Err(format!("space `{other}` isn't one: world or local")),
        };
        let dimensions = match t.get("dimensions") {
            None => None,
            Some(v) => Some(v.as_integer().filter(|d| *d == 2 || *d == 3).ok_or("dimensions is 2 or 3")? as u8),
        };
        let def = EffectDef {
            gpu: flag(t, "gpu", false, "")?,
            world_space: space,
            duration: num(t, "duration", 0.0, "")?.max(0.0),
            looping: flag(t, "looping", true, "")?,
            delay: num(t, "delay", 0.0, "")?.max(0.0),
            prewarm: flag(t, "prewarm", false, "")?,
            max: t.get("max").map(|m| m.as_integer().filter(|m| *m > 0).map(|m| m as u32).ok_or("max is a whole number")).transpose()?,
            dimensions,
            rate: num(emit, "rate", 10.0, "[emit]")?.max(0.0),
            bursts,
            shape,
            direction: vector(emit, "direction", Vec3::Y, "[emit]")?.normalize_or(Vec3::Y),
            spread: num(emit, "spread", point_spread, "[emit]")?,
            speed: range(start, "speed", Range(1.0, 1.0))?,
            lifetime: range(start, "lifetime", Range(1.0, 1.0))?,
            size: range(start, "size", Range(0.1, 0.1))?,
            rotation: range(start, "rotation", Range(0.0, 0.0))?,
            spin: range(start, "spin", Range(0.0, 0.0))?,
            color: start_color,
            inherit: num(start, "inherit", 0.0, "[start]")?,
            gravity: vector(forces, "gravity", Vec3::ZERO, "[forces]")?,
            drag: num(forces, "drag", 0.0, "[forces]")?.max(0.0),
            wind: vector(forces, "wind", Vec3::ZERO, "[forces]")?,
            turbulence,
            attractors,
            size_curve,
            color_curve,
            look,
            collide,
            trail,
            subs,
        };
        def.check()?;
        Ok(def)
    }

    fn check(&self) -> Result<(), String> {
        if self.lifetime.0 <= 0.0 || self.lifetime.1 <= 0.0 {
            return Err("[start] lifetime is more than 0".into());
        }
        if self.gpu {
            let mut cpu_only = Vec::new();
            if self.collide.is_some() {
                cpu_only.push("[collide]");
            }
            if self.trail.is_some() {
                cpu_only.push("[trail]");
            }
            if !self.subs.is_empty() {
                cpu_only.push("[[sub]]");
            }
            if !self.attractors.is_empty() {
                cpu_only.push("attractors");
            }
            if matches!(self.shape, Shape::Mesh { .. }) {
                cpu_only.push("shape = \"mesh\"");
            }
            if self.look.facing == Facing::Mesh {
                cpu_only.push("facing = \"mesh\"");
            }
            if self.inherit != 0.0 {
                cpu_only.push("inherit");
            }
            if self.bursts.len() > 4 {
                cpu_only.push("more than 4 bursts");
            }
            if self.size_curve.len() > 8 || self.color_curve.len() > 8 {
                cpu_only.push("more than 8 over_life points");
            }
            if !cpu_only.is_empty() {
                return Err(format!("gpu = true: {} work on CPU effects only (gpu = false)", cpu_only.join(", ")));
            }
        }
        Ok(())
    }

    /// The most alive at once: the file's `max`, or what its rate, lifetime and bursts need.
    pub fn capacity(&self) -> u32 {
        if let Some(max) = self.max {
            return max;
        }
        let bursts: u32 = self.bursts.iter().map(|b| b.count * if b.every > 0.0 { (self.lifetime.1 / b.every).ceil().max(1.0) as u32 } else { 1 }).sum();
        ((self.rate * self.lifetime.1).ceil() as u32 + bursts).clamp(1, 1_000_000)
    }

    /// The files it names: textures, meshes, sub-effects.
    pub fn files(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Texture::File(f) = &self.look.texture {
            out.push(f.clone());
        }
        if let Shape::Mesh { file } = &self.shape {
            out.push(file.split('#').next().unwrap_or(file).to_string());
        }
        if let Some(m) = &self.look.mesh {
            out.push(m.split('#').next().unwrap_or(m).to_string());
        }
        for s in &self.subs {
            if !s.effect.starts_with("preset:") {
                out.push(s.effect.clone());
            }
        }
        out
    }

    /// A curve's value at `t` (0 to 1 of a life).
    pub fn size_at(&self, t: f32) -> f32 {
        sample(&self.size_curve, t, |a, b, k| a + (b - a) * k)
    }

    pub fn color_at(&self, t: f32) -> LinearRgba {
        sample(&self.color_curve, t, |a: LinearRgba, b: LinearRgba, k| a.mix(&b, k))
    }
}

fn sample<T: Copy>(keys: &[(f32, T)], t: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
    if keys.len() == 1 || t <= keys[0].0 {
        return keys[0].1;
    }
    for w in keys.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-6);
            return lerp(w[0].1, w[1].1, (t - w[0].0) / span);
        }
    }
    keys[keys.len() - 1].1
}

fn unknown(t: &toml::Table, known: &[&str], place: &str) -> Result<(), String> {
    match t.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(format!("{place} has no `{k}`: it has {}", known.join(", "))),
        None => Ok(()),
    }
}

fn number(v: &toml::Value) -> Option<f32> {
    v.as_float().map(|f| f as f32).or_else(|| v.as_integer().map(|i| i as f32))
}

fn vec3(v: &toml::Value) -> Option<Vec3> {
    let l = v.as_array().filter(|l| l.len() == 3)?;
    Some(Vec3::new(number(&l[0])?, number(&l[1])?, number(&l[2])?))
}

/// A colour: "#rrggbb", "#rrggbbaa", or [r, g, b] / [r, g, b, a] from 0 to 1 (sRGB).
pub fn color(v: &toml::Value) -> Result<LinearRgba, String> {
    if let Some(text) = v.as_str() {
        return Srgba::hex(text).map(LinearRgba::from).map_err(|_| format!("`{text}` isn't a colour (\"#rrggbb\" or \"#rrggbbaa\")"));
    }
    let l = v.as_array().filter(|l| l.len() == 3 || l.len() == 4).ok_or("a colour is \"#rrggbb\" or [r, g, b, a]")?;
    let n: Vec<f32> = l.iter().map(number).collect::<Option<_>>().ok_or("a colour is \"#rrggbb\" or [r, g, b, a]")?;
    Ok(Srgba::new(n[0], n[1], n[2], n.get(3).copied().unwrap_or(1.0)).into())
}

/// Over-life points: a list of values spread evenly, or of [t, value] pairs.
fn keys<T>(v: &toml::Value, place: &str, read: impl Fn(&toml::Value) -> Result<T, String>) -> Result<Vec<(f32, T)>, String> {
    let list = v.as_array().filter(|l| !l.is_empty()).ok_or(format!("{place} is a list of values, or of [t, value] pairs"))?;
    let paired = list.iter().all(|e| e.as_array().is_some_and(|p| p.len() == 2 && number(&p[0]).is_some()) && !matches!(e.as_array().map(|p| p.len()), Some(3 | 4)));
    let mut out = Vec::new();
    for (i, e) in list.iter().enumerate() {
        if paired {
            let p = e.as_array().unwrap();
            out.push((number(&p[0]).unwrap().clamp(0.0, 1.0), read(&p[1]).map_err(|m| format!("{place}: {m}"))?));
        } else {
            let t = if list.len() == 1 { 0.0 } else { i as f32 / (list.len() - 1) as f32 };
            out.push((t, read(e).map_err(|m| format!("{place}: {m}"))?));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// Loads `.fx.toml` files, with their sub-effects.
#[derive(Default, TypePath)]
pub struct EffectFileLoader;

impl AssetLoader for EffectFileLoader {
    type Asset = EffectFile;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), context: &mut LoadContext<'_>) -> Result<EffectFile, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = String::from_utf8(bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        let path = context.path().to_string();
        let mut def = EffectDef::parse(&text).map_err(|e| std::io::Error::other(format!("{path}: {e}")))?;
        for sub in &mut def.subs {
            let text = match sub.effect.strip_prefix("preset:") {
                Some(name) => format!("preset = \"{name}\""),
                None => {
                    let bytes = context.read_asset_bytes(sub.effect.clone()).await.map_err(|e| std::io::Error::other(format!("{path}: [[sub]] {}: {e}", sub.effect)))?;
                    String::from_utf8(bytes).map_err(|e| std::io::Error::other(e.to_string()))?
                }
            };
            let mut inner = EffectDef::parse(&text).map_err(|e| std::io::Error::other(format!("{path}: [[sub]] {}: {e}", sub.effect)))?;
            // A sub-effect's own sub-effects aren't run.
            inner.subs.clear();
            sub.def = Some(Box::new(inner));
        }
        Ok(EffectFile { def })
    }

    fn extensions(&self) -> &[&str] {
        &["fx.toml"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_reads() {
        for (name, _) in PRESETS {
            let def = EffectDef::parse(&format!("preset = \"{name}\"")).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(def.capacity() > 0);
            assert!(EffectDef::parse(&format!("preset = \"{name}\"\ngpu = true")).is_ok(), "{name} runs on the GPU too");
        }
    }

    #[test]
    fn a_file_on_a_preset_changes_only_what_it_says() {
        let def = EffectDef::parse("preset = \"fire\"\n[emit]\nrate = 5\n[look]\nglow = 1.0").unwrap();
        assert_eq!(def.rate, 5.0);
        assert_eq!(def.look.glow, 1.0);
        assert!(matches!(def.shape, Shape::Cone { .. }), "the rest is the preset's");
        assert_eq!(def.color_curve.len(), 3);
        assert!((def.color_at(0.4).green - LinearRgba::from(Srgba::hex("#ff9a3c").unwrap()).green).abs() < 1e-4);
    }

    #[test]
    fn says_whats_wrong() {
        let error = |t: &str| EffectDef::parse(t).unwrap_err();
        assert!(error("[emit]\nshape = \"cube\"").contains("isn't one"));
        assert!(error("[start]\nsped = 1").contains("has no `sped`"));
        assert!(error("preset = \"lava\"").contains("isn't a starter effect"));
        assert!(error("gpu = true\n[collide]\nplane = 0").contains("CPU effects only"));
        assert!(error("[over_life]\ncolor = [\"#ff00zz\"]").contains("isn't a colour"));
    }

    #[test]
    fn curves() {
        let def = EffectDef::parse("[over_life]\nsize = [1, 3]\ncolor = [[0.0, \"#000000\"], [0.5, \"#ffffff\"], [1.0, \"#000000\"]]").unwrap();
        assert_eq!(def.size_at(0.5), 2.0);
        assert!((def.color_at(0.5).red - 1.0).abs() < 1e-5);
        assert!(def.color_at(1.0).red.abs() < 1e-5);
    }
}
