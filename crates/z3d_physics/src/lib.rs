//! Z3D's physics: one interface over the physics engine a game picks.
//!
//! A game picks its physics engine in `z3d.toml`:
//!
//! ```toml
//! [physics]
//! engine = "jolt"         # 3D games: "jolt" (the default) or "physx"; 2D games: "rapier"
//! dimensions = 3          # 2 or 3
//! ```
//!
//! Whichever engine it is, scene files and game code use the components here:
//!
//! ```text
//! #Ball
//! RigidBody::Dynamic
//! Collider::Sphere { radius: 0.5 }
//! Restitution(0.8)
//! ```
//!
//! - Bodies: [`RigidBody`], with [`LinearVelocity`] and [`AngularVelocity`] (read them,
//!   or write them to set a body moving), [`Mass`] or [`Density`], [`GravityScale`],
//!   [`LinearDamping`], [`AngularDamping`], [`LockedAxes`], [`Ccd`], [`ConstantForce`]
//!   and [`ConstantTorque`]. Pushes: [`PhysicsCommands::apply_impulse`].
//! - Shapes: [`Collider`], on the body's entity or on its children (a body made of several
//!   shapes). A collider without a body anywhere above it doesn't move. [`Friction`] and
//!   [`Restitution`] (bounciness), [`Sensor`] (detects overlaps without colliding),
//!   [`CollisionLayers`].
//! - Joints: [`Joint`] connects two bodies (or a body and the world): fixed, hinge, slider,
//!   ball or distance, with limits and a [`JointMotor`]; [`JointState`] says where it is.
//! - Characters: [`CharacterController`] moves a kinematic body as a player walks: the game
//!   sets its velocity, z3d adds gravity and slides it along walls, up slopes and steps;
//!   [`CharacterState`] says whether it's on the ground.
//! - Events: [`CollisionStarted`] and [`CollisionEnded`] messages.
//! - Questions: the [`Physics`] system parameter casts rays and shapes, finds overlaps, and
//!   says what touches what.
//! - The world: the [`Gravity`] resource.
//!
//! Units are metres, kilograms and seconds (2D games can use another length unit, such as
//! pixels: `length_unit` in the settings). Physics runs in fixed steps, 60 a second by
//! default, in `FixedPostUpdate`; with the same inputs and seed it gives the same results.
//!
//! Each engine's own features are there too: the engine's crate is re-exported (z3d's Jolt
//! and PhysX bindings `z3d_jolt_sys` and `z3d_physx_sys`, or `bevy_rapier2d`, whose components
//! can be used in scene files by name).

// Without a physics engine, the helpers the engines share go unused.
#![cfg_attr(not(any(feature = "jolt", feature = "physx", feature = "rapier2d")), allow(dead_code))]

#[cfg(not(any(feature = "jolt", feature = "physx", feature = "rapier2d")))]
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use serde::Deserialize;

mod characters;
mod heightfield;
mod joints;
mod mesh;
pub use characters::{CharacterController, CharacterState};
pub use joints::{Joint, JointFrames, JointKind, JointMotor, JointState};
pub use mesh::collider_from_mesh;

#[cfg(feature = "rapier2d")]
mod rapier;
#[cfg(feature = "rapier2d")]
pub use bevy_rapier2d;
#[cfg(any(feature = "jolt", feature = "physx"))]
mod native;
#[cfg(feature = "jolt")]
pub use z3d_jolt_sys;
/// Cloth in the physics world (Jolt's soft bodies), for the engine's cloth module.
#[cfg(feature = "jolt")]
pub use native::cloth;
#[cfg(feature = "physx")]
pub use z3d_physx_sys;

/// Everyday physics types, also in `z3d_engine::prelude`.
pub mod prelude {
    pub use crate::{
        AngularDamping, AngularVelocity, Ccd, CharacterController, CharacterState, Collider, CollisionEnded, CollisionLayers, CollisionStarted, ConstantForce,
        ConstantTorque, Density, Friction, Gravity, GravityScale, Joint, JointKind, JointMotor, JointState, LinearDamping,
        LinearVelocity, LockedAxes, Mass, Physics, PhysicsCommands, PhysicsFilter, RayHit, Restitution, RigidBody, Sensor,
        ShapeHit,
    };
}

// ---------------------------------------------------------------------------------------
// Settings

/// The `[physics]` settings in `z3d.toml`. Without them, a game has no physics engine.
/// While physics runs, they're also a resource.
#[derive(Resource, Deserialize, Debug, Clone, PartialEq)]
#[serde(from = "RawSettings")]
pub struct PhysicsSettings {
    /// Which physics engine the game uses. Left out, it's Jolt for a 3D game and Rapier for
    /// a 2D one.
    pub engine: PhysicsEngine,
    /// 2 or 3.
    pub dimensions: u8,
    /// Gravity, in length units per second squared. Default: 9.81 m/s² down (−Y).
    pub gravity: Option<[f32; 3]>,
    /// Physics steps a second.
    pub steps_per_second: u32,
    /// How many of the game's length units make a metre: 1 for 3D games in metres, or for
    /// example 100 for a 2D game measured in pixels. The engine's tolerances and the
    /// default gravity scale with it.
    pub length_unit: f32,
    /// PhysX only: whether physics runs on an NVIDIA graphics card. `"off"` (the default)
    /// never does, `"auto"` uses one when the computer has it, `"on"` is `"auto"` with a
    /// warning when it can't. See [`PhysicsGpu`].
    pub gpu: PhysicsGpu,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        PhysicsSettings {
            engine: PhysicsEngine::Jolt,
            dimensions: 3,
            gravity: None,
            steps_per_second: 60,
            length_unit: 1.0,
            gpu: PhysicsGpu::Off,
        }
    }
}

/// `[physics]` as it's written: `engine` may be left out.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawSettings {
    engine: Option<PhysicsEngine>,
    dimensions: u8,
    gravity: Option<[f32; 3]>,
    steps_per_second: u32,
    length_unit: f32,
    gpu: PhysicsGpu,
}

impl Default for RawSettings {
    fn default() -> Self {
        let PhysicsSettings { dimensions, gravity, steps_per_second, length_unit, gpu, .. } = PhysicsSettings::default();
        RawSettings { engine: None, dimensions, gravity, steps_per_second, length_unit, gpu }
    }
}

impl From<RawSettings> for PhysicsSettings {
    fn from(raw: RawSettings) -> Self {
        PhysicsSettings {
            engine: raw.engine.unwrap_or(PhysicsEngine::default_for(raw.dimensions)),
            dimensions: raw.dimensions,
            gravity: raw.gravity,
            steps_per_second: raw.steps_per_second,
            length_unit: raw.length_unit,
            gpu: raw.gpu,
        }
    }
}

/// `[physics] gpu`: whether PhysX simulates on an NVIDIA graphics card.
///
/// It can on Windows PCs with an NVIDIA card (GeForce GTX 16 series or RTX and newer) and
/// NVIDIA's GPU library (`PhysXGpu_64.dll`) next to the game, which z3d puts there. Everywhere
/// else, and with every other physics engine, physics runs on the CPU whatever this says.
/// A graphics card pays off with thousands of moving bodies; a small scene is faster on the
/// CPU, so games ask for it: the default is `"off"`.
///
/// The `Z3D_PHYSICS_GPU` environment variable (`auto`, `on` or `off`) overrides it when the
/// game starts, for players and for testing. It's settled when the game starts: [`PhysicsDevice`]
/// says what physics runs on.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum PhysicsGpu {
    /// On the CPU.
    #[default]
    Off,
    /// On the graphics card when it can, otherwise on the CPU.
    Auto,
    /// As `Auto`, and a warning says why when it can't.
    On,
}

impl PhysicsGpu {
    /// The setting, unless `Z3D_PHYSICS_GPU` overrides it.
    pub fn resolved(self) -> PhysicsGpu {
        match std::env::var("Z3D_PHYSICS_GPU").map(|value| value.to_ascii_lowercase()).as_deref() {
            Ok("auto") => PhysicsGpu::Auto,
            Ok("on" | "1" | "true") => PhysicsGpu::On,
            Ok("off" | "0" | "false") => PhysicsGpu::Off,
            _ => self,
        }
    }
}

/// What physics runs on: `gpu` is the graphics card's name when it simulates the bodies,
/// `None` on the CPU. A resource while physics runs.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Default)]
pub struct PhysicsDevice {
    pub gpu: Option<String>,
}

/// The physics engines a game can pick: Jolt or PhysX for a 3D game, Rapier for a 2D one.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PhysicsEngine {
    Jolt,
    Physx,
    Rapier,
}

impl PhysicsEngine {
    pub fn name(self) -> &'static str {
        match self {
            PhysicsEngine::Jolt => "Jolt",
            PhysicsEngine::Physx => "PhysX",
            PhysicsEngine::Rapier => "Rapier",
        }
    }

    /// The engine a game gets when `[physics]` names none: Jolt in 3D, Rapier in 2D.
    pub fn default_for(dimensions: u8) -> PhysicsEngine {
        if dimensions == 2 { PhysicsEngine::Rapier } else { PhysicsEngine::Jolt }
    }
}

impl PhysicsSettings {
    /// Whether the settings make sense, saying what's wrong when they don't.
    pub fn check(&self) -> Result<(), String> {
        if !matches!(self.dimensions, 2 | 3) {
            return Err(format!("[physics] dimensions is {}; it's 2 or 3.", self.dimensions));
        }
        if self.dimensions == 2 && matches!(self.engine, PhysicsEngine::Jolt | PhysicsEngine::Physx) {
            return Err(format!("[physics] {} is 3D only; 2D games use engine = \"rapier\".", self.engine.name()));
        }
        if self.dimensions == 3 && self.engine == PhysicsEngine::Rapier {
            return Err("[physics] Rapier is for 2D games (dimensions = 2); 3D games use engine = \"jolt\" or \"physx\".".into());
        }
        if !(1..=1000).contains(&self.steps_per_second) {
            return Err(format!("[physics] steps_per_second is {}; it's from 1 to 1000.", self.steps_per_second));
        }
        if !(self.length_unit > 0.0 && self.length_unit.is_finite()) {
            return Err("[physics] length_unit must be more than 0.".into());
        }
        if self.gpu == PhysicsGpu::On && self.engine != PhysicsEngine::Physx {
            return Err(format!(
                "[physics] gpu = \"on\" is for engine = \"physx\": {} runs on the CPU. Take the line out, or pick PhysX.",
                self.engine.name()
            ));
        }
        Ok(())
    }

    /// The Cargo feature of `z3d_engine` that builds this engine in.
    pub fn feature(&self) -> &'static str {
        match self.engine {
            PhysicsEngine::Jolt => "jolt",
            PhysicsEngine::Physx => "physx",
            PhysicsEngine::Rapier => "rapier2d",
        }
    }

    /// The default settings for the engine this game is built with (see [`COMPILED`]).
    pub fn compiled() -> Option<Self> {
        let (engine, dimensions) = match COMPILED? {
            "jolt" => (PhysicsEngine::Jolt, 3),
            "physx" => (PhysicsEngine::Physx, 3),
            "rapier2d" => (PhysicsEngine::Rapier, 2),
            _ => return None,
        };
        Some(PhysicsSettings { engine, dimensions, ..default() })
    }

    /// Gravity, from the settings or 9.81 m/s² down.
    pub fn gravity(&self) -> Vec3 {
        self.gravity.map_or(Vec3::new(0.0, -9.81 * self.length_unit, 0.0), Vec3::from_array)
    }
}

/// The physics engine built into this game (by the `z3d_engine` feature z3d turns on).
pub const COMPILED: Option<&str> = if cfg!(feature = "jolt") {
    Some("jolt")
} else if cfg!(feature = "physx") {
    Some("physx")
} else if cfg!(feature = "rapier2d") {
    Some("rapier2d")
} else {
    None
};

const _: () = assert!(
    (cfg!(feature = "jolt") as u8 + cfg!(feature = "physx") as u8 + cfg!(feature = "rapier2d") as u8) <= 1,
    "a game has one physics engine: turn on one of z3d_engine's features jolt, physx and rapier2d"
);

// ---------------------------------------------------------------------------------------
// Bodies

/// Makes an entity a body that physics moves. It needs a [`Collider`] (on it or on its
/// children) to touch anything.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Component, Default, Debug, PartialEq)]
#[require(LinearVelocity, AngularVelocity, Transform)]
pub enum RigidBody {
    /// Moved by gravity, forces and collisions.
    #[default]
    Dynamic,
    /// Never moves (floors, walls). Moving it by its `Transform` teleports it.
    Static,
    /// Moves only as its velocity says, pushing dynamic bodies but never pushed (moving
    /// platforms, doors).
    Kinematic,
}

/// How fast a body moves, in length units a second. Physics updates it every step; write
/// it to set the body moving. In 2D games only `x` and `y` count.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Deref, DerefMut)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct LinearVelocity(pub Vec3);

/// How fast a body turns, in radians a second around each axis. Physics updates it every
/// step; write it to set the body turning. In 2D games only `z` counts.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Deref, DerefMut)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct AngularVelocity(pub Vec3);

/// A body's mass in kilograms, in place of the mass its colliders' sizes and [`Density`]
/// give it.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Mass(pub f32);

impl Default for Mass {
    fn default() -> Self {
        Mass(1.0)
    }
}

/// How heavy a collider is for its size: kilograms per cubic metre (per square metre in
/// 2D). Default 1.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Density(pub f32);

impl Default for Density {
    fn default() -> Self {
        Density(1.0)
    }
}

/// How much gravity pulls a body: 1 is normal, 0 floats, 2 is twice as strong.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct GravityScale(pub f32);

impl Default for GravityScale {
    fn default() -> Self {
        GravityScale(1.0)
    }
}

/// Slows a body's movement over time, like air resistance: 0 (the default) is none.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct LinearDamping(pub f32);

/// Slows a body's turning over time: 0 (the default) is none.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct AngularDamping(pub f32);

/// Stops a body moving along or turning around some axes, such as a character that
/// mustn't fall over: `LockedAxes { rotate_x: true, rotate_z: true }`.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct LockedAxes {
    pub translate_x: bool,
    pub translate_y: bool,
    pub translate_z: bool,
    pub rotate_x: bool,
    pub rotate_y: bool,
    pub rotate_z: bool,
}

/// Continuous collision detection: a fast, small body (a bullet) is checked along its whole
/// path each step, so it can't pass through thin walls.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Ccd;

/// A force pushing a body every step (in newtons), until removed or changed.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Deref, DerefMut)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct ConstantForce(pub Vec3);

/// A torque turning a body every step, until removed or changed. In 2D only `z` counts.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Deref, DerefMut)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct ConstantTorque(pub Vec3);

// ---------------------------------------------------------------------------------------
// Shapes

/// A shape that collides. On a [`RigidBody`]'s entity or its children; without a body
/// above it, it stays where it is (like a static body).
///
/// Sizes are in the entity's own units, and the entity's `Transform` scale applies.
#[derive(Component, Reflect, Debug, Clone, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub enum Collider {
    /// 3D. A ball.
    Sphere { radius: f32 },
    /// 3D. A box, `half_size` from its centre to each side.
    Cuboid { half_size: Vec3 },
    /// 3D. A cylinder with rounded ends, along Y: `half_length` is half the straight part.
    Capsule { radius: f32, half_length: f32 },
    /// 3D. Along Y.
    Cylinder { radius: f32, half_height: f32 },
    /// 3D. Along Y, its point up, centred halfway up.
    Cone { radius: f32, height: f32 },
    /// 3D. The smallest convex shape around these points.
    ConvexHull { points: Vec<Vec3> },
    /// 3D. Triangles, three indices into `vertices` each. Best for static level geometry:
    /// a dynamic body made of triangles collides poorly.
    TriMesh { vertices: Vec<Vec3>, indices: Vec<[u32; 3]> },
    /// 3D. The convex shape around the entity's `Mesh3d`, once it's loaded.
    ConvexHullFromMesh,
    /// 3D. The triangles of the entity's `Mesh3d`, once it's loaded.
    TriMeshFromMesh,
    /// 3D. Ground from a grid of heights, such as terrain: `columns` samples along X by `rows`
    /// along Z, row after row (the sample at `column`, `row` is `heights[row * columns +
    /// column]`). `scale.x` and `scale.z` are the distances between samples, and `scale.y`
    /// multiplies each height.
    ///
    /// The grid is centred on the entity in X and Z, and heights are measured from its origin:
    /// sample (`column`, `row`) is at `x = (column - (columns - 1) / 2) * scale.x`,
    /// `y = height * scale.y`, `z = (row - (rows - 1) / 2) * scale.z`. Each square between four
    /// samples is two triangles, split along the diagonal from sample (`column`, `row`) to
    /// (`column + 1`, `row + 1`); every engine splits it the same way, so heights between
    /// samples match.
    ///
    /// `holes` is empty (no holes) or has one entry per sample, in the same order as
    /// `heights`: a `true` sample takes away every triangle it's a corner of, as a Terrain3D
    /// hole does. For static (or kinematic) bodies: a dynamic body can't be made of one. Jolt
    /// and PhysX keep heights in 16 bits: each to within a 65535th of the heightfield's height
    /// range (1.5 cm over 1000 m).
    Heightfield { heights: Vec<f32>, columns: u32, rows: u32, scale: Vec3, holes: Vec<bool> },
    /// 2D. A disc.
    Circle { radius: f32 },
    /// 2D. `half_size` from its centre to each side.
    Rectangle { half_size: Vec2 },
    /// 2D. A rectangle with rounded ends, along Y: `half_length` is half the straight part.
    Capsule2d { radius: f32, half_length: f32 },
    /// 2D. The smallest convex shape around these points.
    ConvexPolygon { points: Vec<Vec2> },
    /// 2D. Connected line segments (ground, walls), through the points in order.
    Polyline { points: Vec<Vec2> },
}

impl Default for Collider {
    fn default() -> Self {
        Collider::Cuboid { half_size: Vec3::splat(0.5) }
    }
}

impl Collider {
    /// Whether this is a 2D shape (else 3D).
    pub fn is_2d(&self) -> bool {
        matches!(
            self,
            Collider::Circle { .. }
                | Collider::Rectangle { .. }
                | Collider::Capsule2d { .. }
                | Collider::ConvexPolygon { .. }
                | Collider::Polyline { .. }
        )
    }

    /// Whether the shape comes from the entity's mesh.
    pub fn from_mesh(&self) -> bool {
        matches!(self, Collider::ConvexHullFromMesh | Collider::TriMeshFromMesh)
    }

    /// The variant's name, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Collider::Sphere { .. } => "Sphere",
            Collider::Cuboid { .. } => "Cuboid",
            Collider::Capsule { .. } => "Capsule",
            Collider::Cylinder { .. } => "Cylinder",
            Collider::Cone { .. } => "Cone",
            Collider::ConvexHull { .. } => "ConvexHull",
            Collider::TriMesh { .. } => "TriMesh",
            Collider::ConvexHullFromMesh => "ConvexHullFromMesh",
            Collider::TriMeshFromMesh => "TriMeshFromMesh",
            Collider::Heightfield { .. } => "Heightfield",
            Collider::Circle { .. } => "Circle",
            Collider::Rectangle { .. } => "Rectangle",
            Collider::Capsule2d { .. } => "Capsule2d",
            Collider::ConvexPolygon { .. } => "ConvexPolygon",
            Collider::Polyline { .. } => "Polyline",
        }
    }

    /// For a [`Collider::Heightfield`]: where sample (`column`, `row`) is, in the collider's
    /// own space. `None` for other shapes, or a sample past the grid.
    pub fn heightfield_point(&self, column: u32, row: u32) -> Option<Vec3> {
        let Collider::Heightfield { heights, columns, rows, scale, .. } = self else { return None };
        let height = *heights.get(usize::try_from(u64::from(row) * u64::from(*columns) + u64::from(column)).ok()?)?;
        (column < *columns && row < *rows).then(|| heightfield::point(*columns, *rows, *scale, column, row, height))
    }

    /// For a [`Collider::Heightfield`]: its triangles, without the holes. Each is three sample
    /// indices (`row * columns + column`), wound counter-clockwise seen from above. Empty for
    /// other shapes, or a heightfield whose sizes don't add up.
    pub fn heightfield_triangles(&self) -> Vec<[u32; 3]> {
        let Collider::Heightfield { heights, columns, rows, scale, holes } = self else { return Vec::new() };
        if heightfield::check(heights, *columns, *rows, *scale, holes).is_err() {
            return Vec::new();
        }
        let (columns, rows) = (*columns, *rows);
        let mut triangles = Vec::with_capacity(2 * (columns as usize - 1) * (rows as usize - 1));
        for row in 0..rows - 1 {
            for column in 0..columns - 1 {
                let [z_side, x_side] = heightfield::triangles(columns, column, row);
                let (z_gone, x_gone) = heightfield::holed(holes, columns, column, row);
                if !z_gone {
                    triangles.push(z_side);
                }
                if !x_gone {
                    triangles.push(x_side);
                }
            }
        }
        triangles
    }
}

/// How much a collider grips what it slides on: 0 is ice, 1 is rubber. Default 0.5. Two
/// touching colliders use the average of theirs.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Friction(pub f32);

impl Default for Friction {
    fn default() -> Self {
        Friction(0.5)
    }
}

/// How bouncy a collider is: 0 (the default) doesn't bounce, 1 bounces back as fast as it
/// came. Two touching colliders bounce as much as the bouncier one, so a bouncy ball
/// bounces on any floor.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Restitution(pub f32);

/// A collider that detects what overlaps it ([`CollisionStarted`], [`CollisionEnded`])
/// without anything bumping into it: trigger zones, pickups.
#[derive(Component, Reflect, Default, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct Sensor;

/// Which colliders collide: two collide when each one's `member_of` shares a layer with the
/// other's `collides_with`. Layers are bits: `0b1` is layer 0, `0b10` layer 1 and so on.
/// Default: member of layer 0, collides with every layer.
#[derive(Component, Reflect, Debug, Clone, Copy, PartialEq, Eq)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct CollisionLayers {
    pub member_of: u32,
    pub collides_with: u32,
}

impl Default for CollisionLayers {
    fn default() -> Self {
        CollisionLayers { member_of: 1, collides_with: u32::MAX }
    }
}

// ---------------------------------------------------------------------------------------
// The world, events, pushes and questions

/// Gravity, in length units per second squared. Starts as the settings say.
#[derive(Resource, Reflect, Debug, Clone, Copy, PartialEq, Deref, DerefMut)]
#[reflect(Resource, Debug, PartialEq)]
pub struct Gravity(pub Vec3);

/// Two colliders started touching (or overlapping, for a [`Sensor`]). `a` and `b` are the
/// colliders' entities, `body_a` and `body_b` their bodies' (the collider itself when it
/// has no body).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionStarted {
    pub a: Entity,
    pub b: Entity,
    pub body_a: Entity,
    pub body_b: Entity,
}

/// Two colliders stopped touching. Also sent when one of them is removed.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionEnded {
    pub a: Entity,
    pub b: Entity,
    pub body_a: Entity,
    pub body_b: Entity,
}

impl CollisionStarted {
    /// The other collider, when `entity` is one of the two.
    pub fn other(&self, entity: Entity) -> Option<Entity> {
        other(self.a, self.b, self.body_a, self.body_b, entity)
    }
}

impl CollisionEnded {
    /// The other collider, when `entity` is one of the two.
    pub fn other(&self, entity: Entity) -> Option<Entity> {
        other(self.a, self.b, self.body_a, self.body_b, entity)
    }
}

fn other(a: Entity, b: Entity, body_a: Entity, body_b: Entity, entity: Entity) -> Option<Entity> {
    if entity == a || entity == body_a {
        Some(b)
    } else if entity == b || entity == body_b {
        Some(a)
    } else {
        None
    }
}

/// Pushes waiting for the next physics step.
#[derive(Resource, Default, Debug)]
pub struct PendingImpulses(pub Vec<Impulse>);

/// One push: a change of momentum, applied at the next physics step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impulse {
    pub body: Entity,
    /// In newton-seconds (kg·m/s).
    pub linear: Vec3,
    /// Around each axis; in 2D only `z` counts.
    pub angular: Vec3,
    /// Where on the body, in world space; `None` for its centre of mass.
    pub at: Option<Vec3>,
}

/// Pushes for a body: `commands.entity(ball).apply_impulse(Vec3::Y * 5.0)`.
pub trait PhysicsCommands {
    /// Changes the body's momentum at once (a kick, a jump), at its centre of mass.
    fn apply_impulse(&mut self, impulse: Vec3) -> &mut Self;
    /// Changes the body's momentum at a point in the world, which also turns it.
    fn apply_impulse_at(&mut self, impulse: Vec3, point: Vec3) -> &mut Self;
    /// Changes how fast the body turns, at once. In 2D only `z` counts.
    fn apply_angular_impulse(&mut self, impulse: Vec3) -> &mut Self;
}

impl PhysicsCommands for EntityCommands<'_> {
    fn apply_impulse(&mut self, impulse: Vec3) -> &mut Self {
        queue_impulse(self, impulse, Vec3::ZERO, None)
    }

    fn apply_impulse_at(&mut self, impulse: Vec3, point: Vec3) -> &mut Self {
        queue_impulse(self, impulse, Vec3::ZERO, Some(point))
    }

    fn apply_angular_impulse(&mut self, impulse: Vec3) -> &mut Self {
        queue_impulse(self, Vec3::ZERO, impulse, None)
    }
}

fn queue_impulse<'a, 'b>(commands: &'b mut EntityCommands<'a>, linear: Vec3, angular: Vec3, at: Option<Vec3>) -> &'b mut EntityCommands<'a> {
    commands.queue(move |entity: EntityWorldMut| {
        let body = entity.id();
        let world = entity.into_world_mut();
        world.get_resource_or_init::<PendingImpulses>().0.push(Impulse { body, linear, angular, at });
    })
}

/// Which colliders a ray, shape cast or overlap test can find.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsFilter {
    /// Only colliders that are members of these layers (see [`CollisionLayers`]).
    pub layers: u32,
    /// Colliders (or bodies, meaning all their colliders) to leave out, such as the one
    /// casting.
    pub exclude: Vec<Entity>,
    /// Whether [`Sensor`]s count. Default: no.
    pub include_sensors: bool,
}

impl Default for PhysicsFilter {
    fn default() -> Self {
        PhysicsFilter { layers: u32::MAX, exclude: Vec::new(), include_sensors: false }
    }
}

impl PhysicsFilter {
    /// A filter that leaves these out.
    pub fn excluding(entities: impl IntoIterator<Item = Entity>) -> Self {
        PhysicsFilter { exclude: entities.into_iter().collect(), ..default() }
    }
}

/// Where a ray hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    /// The collider hit.
    pub entity: Entity,
    /// Its body (the collider itself when it has none).
    pub body: Entity,
    /// How far along the ray.
    pub distance: f32,
    /// The point hit, in world space.
    pub point: Vec3,
    /// The surface's direction at that point, pointing out of the collider.
    pub normal: Vec3,
}

/// Where a moving shape first touched something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeHit {
    /// The collider hit.
    pub entity: Entity,
    /// Its body (the collider itself when it has none).
    pub body: Entity,
    /// How far the shape moved before touching it.
    pub distance: f32,
    /// The point of contact, in world space.
    pub point: Vec3,
    /// The surface's direction at that point, pointing out of the collider hit.
    pub normal: Vec3,
}

#[cfg(feature = "rapier2d")]
pub use rapier::Physics;
#[cfg(any(feature = "jolt", feature = "physx"))]
pub use native::Physics;
/// The physics step of a 3D game, in `FixedPostUpdate`: systems `.before(PhysicsStep)` set
/// things for the coming step, systems `.after(PhysicsStep)` read its results.
#[cfg(any(feature = "jolt", feature = "physx"))]
pub use native::NativeSystems as PhysicsStep;

/// Questions to the physics engine. Every engine answers the same methods:
///
/// - `cast_ray(origin, direction, max_distance, &filter) -> Option<RayHit>`
/// - `cast_ray_all(origin, direction, max_distance, &filter) -> Vec<RayHit>`, nearest first
/// - `cast_shape(&shape, origin, rotation, direction, max_distance, &filter) -> Option<ShapeHit>`
/// - `overlaps(&shape, position, rotation, &filter) -> Vec<Entity>`: colliders overlapping it
/// - `touching(entity) -> Vec<Entity>`: colliders touching this collider or body now
///
/// In 2D games positions and directions are still `Vec3`s; `z` is ignored.
// (This one is for games without a physics engine, no `[physics]` in z3d.toml: nothing is
// ever hit. Each engine has its own, with the same methods, documented here.)
#[cfg(not(any(feature = "jolt", feature = "physx", feature = "rapier2d")))]
#[derive(SystemParam)]
pub struct Physics<'w, 's> {
    gravity: Res<'w, Gravity>,
    _state: Local<'s, ()>,
}

#[cfg(not(any(feature = "jolt", feature = "physx", feature = "rapier2d")))]
impl Physics<'_, '_> {
    pub fn cast_ray(&self, _origin: Vec3, _direction: Dir3, _max_distance: f32, _filter: &PhysicsFilter) -> Option<RayHit> {
        None
    }
    pub fn cast_ray_all(&self, _origin: Vec3, _direction: Dir3, _max_distance: f32, _filter: &PhysicsFilter) -> Vec<RayHit> {
        Vec::new()
    }
    pub fn cast_shape(
        &self,
        _shape: &Collider,
        _origin: Vec3,
        _rotation: Quat,
        _direction: Dir3,
        _max_distance: f32,
        _filter: &PhysicsFilter,
    ) -> Option<ShapeHit> {
        None
    }
    pub fn overlaps(&self, _shape: &Collider, _position: Vec3, _rotation: Quat, _filter: &PhysicsFilter) -> Vec<Entity> {
        Vec::new()
    }
    pub fn touching(&self, _entity: Entity) -> Vec<Entity> {
        Vec::new()
    }
    pub fn gravity(&self) -> Vec3 {
        self.gravity.0
    }
}

// ---------------------------------------------------------------------------------------
// The plugin

/// Physics for a game: the shared components always (so scene files using them load), and
/// the physics engine the settings pick.
pub struct PhysicsPlugin {
    pub settings: Option<PhysicsSettings>,
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<RigidBody>()
            .register_type::<LinearVelocity>()
            .register_type::<AngularVelocity>()
            .register_type::<Mass>()
            .register_type::<Density>()
            .register_type::<GravityScale>()
            .register_type::<LinearDamping>()
            .register_type::<AngularDamping>()
            .register_type::<LockedAxes>()
            .register_type::<Ccd>()
            .register_type::<ConstantForce>()
            .register_type::<ConstantTorque>()
            .register_type::<Collider>()
            .register_type::<Friction>()
            .register_type::<Restitution>()
            .register_type::<Sensor>()
            .register_type::<CollisionLayers>()
            .register_type::<Gravity>()
            .register_type::<Joint>()
            .register_type::<JointKind>()
            .register_type::<JointMotor>()
            .register_type::<JointState>()
            .register_type::<CharacterController>()
            .register_type::<CharacterState>()
            .init_resource::<PendingImpulses>()
            .add_message::<CollisionStarted>()
            .add_message::<CollisionEnded>();
        let settings = self.settings.clone();
        app.insert_resource(Gravity(settings.as_ref().map_or(Vec3::new(0.0, -9.81, 0.0), PhysicsSettings::gravity)));
        let Some(settings) = settings else {
            if let Some(compiled) = COMPILED {
                warn!("The game is built with the {compiled} physics engine, but z3d.toml has no [physics]; physics is off.");
            }
            return;
        };
        if let Err(problem) = settings.check() {
            panic!("z3d.toml: {problem}");
        }
        match COMPILED {
            Some(compiled) if compiled == settings.feature() => {}
            Some(compiled) => panic!(
                "z3d.toml picks the {} physics engine ({}D), but the game is built with {compiled}. z3d builds the \
                 engine z3d.toml picks; when building without z3d, turn on z3d_engine's feature \"{}\" in Cargo.toml.",
                settings.engine.name(),
                settings.dimensions,
                settings.feature()
            ),
            None => panic!(
                "z3d.toml picks the {} physics engine, but the game is built without it. z3d builds the engine \
                 z3d.toml picks; when building without z3d, turn on z3d_engine's feature \"{}\" in Cargo.toml.",
                settings.engine.name(),
                settings.feature()
            ),
        }
        app.insert_resource(Time::<Fixed>::from_hz(f64::from(settings.steps_per_second)))
            .insert_resource(settings.clone())
            // On the CPU, unless PhysX finds a graphics card (native.rs).
            .init_resource::<PhysicsDevice>();
        joints::add_shared_joint_systems(app);
        #[cfg(feature = "rapier2d")]
        app.add_plugins(rapier::RapierBackend { settings: settings.clone() });
        #[cfg(any(feature = "jolt", feature = "physx"))]
        app.add_plugins(native::NativeBackend { settings: settings.clone() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(text: &str) -> Result<PhysicsSettings, String> {
        let settings: PhysicsSettings = toml::from_str(text).map_err(|e| e.to_string())?;
        settings.check()?;
        Ok(settings)
    }

    #[test]
    fn settings_pick_one_engine_and_check_it() {
        let default = settings("").unwrap();
        assert_eq!((default.engine, default.dimensions, default.feature()), (PhysicsEngine::Jolt, 3, "jolt"));
        // Without an engine named: Jolt in 3D, Rapier in 2D.
        let flat = settings("dimensions = 2").unwrap();
        assert_eq!((flat.engine, flat.feature()), (PhysicsEngine::Rapier, "rapier2d"));
        assert!(settings("engine = \"rapier\"").unwrap_err().contains("Rapier is for 2D games"));
        assert_eq!(default.gravity(), Vec3::new(0.0, -9.81, 0.0));
        let pixels = settings("engine = \"rapier\"\ndimensions = 2\nlength_unit = 100.0").unwrap();
        assert_eq!(pixels.feature(), "rapier2d");
        assert!((pixels.gravity() - Vec3::new(0.0, -981.0, 0.0)).length() < 1e-3);
        assert_eq!(settings("engine = \"physx\"").unwrap().feature(), "physx");
        let error = settings("engine = \"jolt\"\ndimensions = 2").unwrap_err();
        assert!(error.contains("Jolt is 3D only"), "{error}");
        assert!(settings("engine = \"havok\"").unwrap_err().contains("jolt"));
        assert!(settings("engine = \"avian\"").is_err());
        assert!(settings("dimensions = 4").unwrap_err().contains("2 or 3"));
        assert!(settings("enigne = \"jolt\"").unwrap_err().contains("engine"));
        // Physics on a graphics card is PhysX's: off unless a game asks, and "on" only with PhysX.
        assert_eq!(default.gpu, PhysicsGpu::Off);
        assert_eq!(settings("engine = \"physx\"").unwrap().gpu, PhysicsGpu::Off);
        assert_eq!(settings("engine = \"physx\"\ngpu = \"auto\"").unwrap().gpu, PhysicsGpu::Auto);
        assert_eq!(settings("engine = \"physx\"\ngpu = \"on\"").unwrap().gpu, PhysicsGpu::On);
        assert!(settings("engine = \"jolt\"\ngpu = \"on\"").unwrap_err().contains("physx"));
        assert!(settings("engine = \"physx\"\ngpu = \"maybe\"").is_err());
    }

    fn ground(holes: Vec<bool>) -> Collider {
        Collider::Heightfield { heights: vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], columns: 3, rows: 3, scale: Vec3::new(1.0, 2.0, 1.0), holes }
    }

    #[test]
    fn heightfields_are_centred_split_one_way_and_holed_by_samples() {
        let field = ground(Vec::new());
        assert_eq!(field.heightfield_point(0, 0), Some(Vec3::new(-1.0, 0.0, -1.0)));
        assert_eq!(field.heightfield_point(1, 1), Some(Vec3::new(0.0, 2.0, 0.0)));
        assert_eq!(field.heightfield_point(3, 0), None);
        let triangles = field.heightfield_triangles();
        assert_eq!(triangles.len(), 8);
        // Square (0, 0): split from sample 0 to sample 4, the +Z side's triangle first.
        assert_eq!(&triangles[..2], &[[0, 3, 4], [0, 4, 1]]);
        let place = |i: u32| field.heightfield_point(i % 3, i / 3).unwrap();
        for [a, b, c] in &triangles {
            assert!((place(*b) - place(*a)).cross(place(*c) - place(*a)).y > 0.0, "every triangle faces up");
        }
        // The middle sample is a corner of six of the eight triangles.
        let mut holes = vec![false; 9];
        holes[4] = true;
        assert_eq!(ground(holes).heightfield_triangles(), vec![[1, 5, 2], [3, 6, 7]]);
    }

    #[test]
    fn heightfields_that_dont_add_up_say_why() {
        let problem = |columns: u32, rows: u32, heights: &[f32], scale: Vec3, holes: &[bool]| heightfield::check(heights, columns, rows, scale, holes).unwrap_err();
        assert!(problem(1, 3, &[0.0; 3], Vec3::ONE, &[]).contains("at least 2 columns"));
        assert!(problem(3, 2, &[0.0; 5], Vec3::ONE, &[]).contains("needs 6 heights; it has 5"));
        assert!(problem(2, 2, &[0.0; 4], Vec3::ONE, &[true]).contains("one per sample"));
        assert!(problem(2, 2, &[0.0; 4], Vec3::new(1.0, 0.0, 1.0), &[]).contains("more than 0"));
        assert!(problem(2, 2, &[0.0, f32::NAN, 0.0, 0.0], Vec3::ONE, &[]).contains("mark holes in `holes`"));
        assert!(heightfield::check(&[0.0; 4], 2, 2, Vec3::ONE, &[false; 4]).is_ok());
        assert!(Collider::Heightfield { heights: vec![0.0; 3], columns: 2, rows: 2, scale: Vec3::ONE, holes: Vec::new() }.heightfield_triangles().is_empty());
    }

    #[cfg(feature = "rapier2d")]
    #[test]
    fn a_heightfield_is_refused_in_2d() {
        let refused = rapier::native_collider(&ground(Vec::new())).err();
        assert_eq!(refused.as_deref(), Some("`Collider::Heightfield` is a 3D shape, and this game's physics is 2D"));
    }
}
