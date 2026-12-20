//! Jolt Physics for z3d: the declarations of z3d's C interface to Jolt
//! (`wrapper/z3d_jolt.cpp`), and safe Rust types over them: [`World`] and [`Shape`].
//!
//! Positions and directions are `[f32; 3]`, rotations `[f32; 4]` (x, y, z, w). Bodies are
//! Jolt's ids; [`NO_BODY`] means none.

use std::ffi::{CStr, c_char};

/// An id that's no body.
pub const NO_BODY: u32 = u32::MAX;

#[repr(C)]
struct RawWorld {
    _private: [u8; 0],
}

#[repr(C)]
struct RawShape {
    _private: [u8; 0],
}

#[repr(C)]
struct RawJoint {
    _private: [u8; 0],
}

/// What a joint lets move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum JointKind {
    #[default]
    Fixed = 0,
    Hinge = 1,
    Slider = 2,
    Ball = 3,
    Distance = 4,
}

/// A joint motor: none, driving at a speed, or holding a position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MotorMode {
    #[default]
    Off = 0,
    Speed = 1,
    Position = 2,
}

/// A new joint's settings, in world space: the points on each body, and each body's axis
/// (the hinge's or slider's) with a direction across it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct JointSettings {
    pub point1: [f32; 3],
    pub point2: [f32; 3],
    pub axis1: [f32; 3],
    pub normal1: [f32; 3],
    pub axis2: [f32; 3],
    pub normal2: [f32; 3],
    /// Radians for hinges (Jolt's hinge limits must include 0, the starting angle); length
    /// units for sliders and distances.
    pub limit_min: f32,
    pub limit_max: f32,
    /// The motor's speed (radians or length units a second) or position.
    pub motor_target: f32,
    /// The most force (or torque) the motor uses.
    pub max_force: f32,
    pub kind: JointKind,
    pub has_limits: bool,
    pub motor: MotorMode,
    /// Whether the two bodies still collide with each other.
    pub collide: bool,
}

#[repr(C)]
struct RawCharacter {
    _private: [u8; 0],
}

/// A new character's settings.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CharacterSettings {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub up: [f32; 3],
    /// The steepest slope it walks up, in radians.
    pub max_slope: f32,
    /// The highest step it walks up; 0 for none.
    pub step_height: f32,
    /// How far down it keeps to the floor; 0 for not at all.
    pub snap_down: f32,
    /// The most force it pushes bodies with (newtons); 0 for not at all.
    pub max_strength: f32,
    pub mass: f32,
    pub member: u32,
    pub collides: u32,
}

/// Where a character is on the ground.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Ground {
    On = 0,
    TooSteep = 1,
    NotHeld = 2,
    #[default]
    InAir = 3,
}

/// A character after an update.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CharacterState {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub ground_normal: [f32; 3],
    /// The body it stands on, or [`NO_BODY`].
    pub ground_body: u32,
    pub ground: Ground,
}

/// A character in a [`World`]: remove it with [`World::remove_character`].
#[derive(Debug)]
pub struct Character(*mut RawCharacter);

// SAFETY: only used through `&mut World`.
unsafe impl Send for Character {}
unsafe impl Sync for Character {}

/// A joint in a [`World`]: remove it with [`World::remove_joint`].
#[derive(Debug)]
pub struct Joint(*mut RawJoint);

// SAFETY: only used through `&mut World`.
unsafe impl Send for Joint {}
unsafe impl Sync for Joint {}

/// How a body moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Motion {
    Static = 0,
    Kinematic = 1,
    Dynamic = 2,
}

/// A new body's settings.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BodySettings {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub member: u32,
    pub collides: u32,
    pub friction: f32,
    pub restitution: f32,
    pub gravity_scale: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// In place of the mass the shapes give; 0 for none.
    pub mass: f32,
    pub motion: Motion,
    pub sensor: bool,
    pub ccd: bool,
    /// Which ways it can move and turn: bits for translation X, Y, Z, then rotation X, Y, Z.
    pub allowed_dofs: u8,
}

impl Default for BodySettings {
    fn default() -> Self {
        BodySettings {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            member: 1,
            collides: u32::MAX,
            friction: 0.5,
            restitution: 0.0,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            mass: 0.0,
            motion: Motion::Dynamic,
            sensor: false,
            ccd: false,
            allowed_dofs: 0b11_1111,
        }
    }
}

/// Two colliders started (`added`) or stopped touching: bodies and, for bodies made of
/// several shapes, which part.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContactEvent {
    pub body1: u32,
    pub sub1: u32,
    pub body2: u32,
    pub sub2: u32,
    pub added: u8,
}

#[repr(C)]
struct RawFilter {
    layers: u32,
    include_sensors: u8,
    exclude: *const u32,
    exclude_len: u32,
}

/// What a query found.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Hit {
    pub body: u32,
    /// Which part, for a body made of several shapes (else 0).
    pub sub: u32,
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Which bodies a query can find.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub layers: u32,
    pub include_sensors: bool,
    pub exclude: Vec<u32>,
}

impl Filter {
    fn raw(&self) -> RawFilter {
        RawFilter {
            layers: self.layers,
            include_sensors: u8::from(self.include_sensors),
            exclude: self.exclude.as_ptr(),
            exclude_len: self.exclude.len() as u32,
        }
    }
}

unsafe extern "C" {
    fn zj_shape_sphere(radius: f32, density: f32) -> *mut RawShape;
    fn zj_shape_box(hx: f32, hy: f32, hz: f32, density: f32) -> *mut RawShape;
    fn zj_shape_capsule(half_length: f32, radius: f32, density: f32) -> *mut RawShape;
    fn zj_shape_cylinder(half_height: f32, radius: f32, density: f32) -> *mut RawShape;
    fn zj_shape_convex_hull(points: *const f32, count: u32, density: f32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zj_shape_mesh(vertices: *const f32, vertex_count: u32, triangles: *const u32, triangle_count: u32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zj_shape_heightfield(heights: *const f32, holes: *const u8, columns: u32, rows: u32, sx: f32, sy: f32, sz: f32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zj_shape_scaled(shape: *const RawShape, sx: f32, sy: f32, sz: f32) -> *mut RawShape;
    fn zj_shape_compound(shapes: *const *const RawShape, positions: *const f32, rotations: *const f32, count: u32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zj_shape_release(shape: *mut RawShape);

    fn zj_world_create(max_bodies: u32, threads: u32) -> *mut RawWorld;
    fn zj_world_destroy(world: *mut RawWorld);
    fn zj_world_set_gravity(world: *mut RawWorld, x: f32, y: f32, z: f32);
    fn zj_world_optimize(world: *mut RawWorld);
    fn zj_world_step(world: *mut RawWorld, dt: f32) -> u32;
    fn zj_world_contact_events(world: *mut RawWorld, out: *mut ContactEvent, capacity: u32) -> u32;

    fn zj_body_add(world: *mut RawWorld, shape: *const RawShape, settings: *const BodySettings) -> u32;
    fn zj_body_remove(world: *mut RawWorld, id: u32);
    fn zj_body_set_transform(world: *mut RawWorld, id: u32, position: *const f32, rotation: *const f32);
    fn zj_body_set_velocity(world: *mut RawWorld, id: u32, linear: *const f32, angular: *const f32);
    fn zj_body_add_force(world: *mut RawWorld, id: u32, force: *const f32, torque: *const f32);
    fn zj_body_add_impulse(world: *mut RawWorld, id: u32, impulse: *const f32, point: *const f32, angular: *const f32);
    fn zj_body_state(world: *mut RawWorld, id: u32, position: *mut f32, rotation: *mut f32, linear: *mut f32, angular: *mut f32);

    fn zj_cast_ray(world: *mut RawWorld, origin: *const f32, direction: *const f32, filter: *const RawFilter, hit: *mut Hit) -> bool;
    fn zj_cast_ray_all(world: *mut RawWorld, origin: *const f32, direction: *const f32, filter: *const RawFilter, out: *mut Hit, capacity: u32) -> u32;
    fn zj_cast_shape(world: *mut RawWorld, shape: *const RawShape, position: *const f32, rotation: *const f32, direction: *const f32, filter: *const RawFilter, hit: *mut Hit) -> bool;
    fn zj_character_add(world: *mut RawWorld, shape: *const RawShape, settings: *const CharacterSettings, inner_body: *mut u32) -> *mut RawCharacter;
    fn zj_character_remove(world: *mut RawWorld, character: *mut RawCharacter);
    fn zj_character_set_position(world: *mut RawWorld, character: *mut RawCharacter, position: *const f32);
    fn zj_character_update(world: *mut RawWorld, character: *mut RawCharacter, dt: f32, velocity: *const f32, gravity: *const f32, out: *mut CharacterState);
    fn zj_joint_add(world: *mut RawWorld, body1: u32, body2: u32, settings: *const JointSettings) -> *mut RawJoint;
    fn zj_joint_remove(world: *mut RawWorld, joint: *mut RawJoint);
    fn zj_overlaps(world: *mut RawWorld, shape: *const RawShape, position: *const f32, rotation: *const f32, filter: *const RawFilter, out: *mut Hit, capacity: u32) -> u32;

    fn zj_cloth_add(world: *mut RawWorld, settings: *const RawClothSettings, error: *mut c_char, error_len: u32) -> u32;
    fn zj_cloth_vertex_count(world: *mut RawWorld, id: u32) -> u32;
    fn zj_cloth_skin(world: *mut RawWorld, id: u32, joints: *const f32, joint_count: u32, hard: u8);
    fn zj_cloth_read(world: *mut RawWorld, id: u32, positions: *mut f32, velocities: *mut f32, capacity: u32) -> u32;
    fn zj_cloth_write(world: *mut RawWorld, id: u32, positions: *const f32, velocities: *const f32, count: u32);
    fn zj_cloth_set(world: *mut RawWorld, id: u32, iterations: u32, linear_damping: f32, gravity_scale: f32, max_distance_scale: f32);
    fn zj_cloth_shift(world: *mut RawWorld, id: u32, by: *const f32);
    fn zj_cloth_sleep(world: *mut RawWorld, id: u32, asleep: u8);
    fn zj_cloth_collider_add(world: *mut RawWorld, shape: *const RawShape, position: *const f32, rotation: *const f32, friction: f32) -> u32;
    fn zj_cloth_collider_move(world: *mut RawWorld, id: u32, position: *const f32, rotation: *const f32, dt: f32);
    fn zj_ignore_pair(world: *mut RawWorld, body1: u32, body2: u32, ignore: u8);
}

#[repr(C)]
struct RawClothSettings {
    positions: *const f32,
    inv_masses: *const f32,
    faces: *const u32,
    inv_binds: *const f32,
    skin_joints: *const u32,
    skin_weights: *const f32,
    max_distances: *const f32,
    back_stops: *const f32,
    vertex_count: u32,
    face_count: u32,
    joint_count: u32,
    position: [f32; 3],
    rotation: [f32; 4],
    member: u32,
    collides: u32,
    iterations: u32,
    compliance: f32,
    shear_compliance: f32,
    bend_compliance: f32,
    lra_multiplier: f32,
    back_stop_radius: f32,
    linear_damping: f32,
    max_velocity: f32,
    friction: f32,
    restitution: f32,
    gravity_scale: f32,
    vertex_radius: f32,
    bend: u8,
    lra: u8,
}

/// How a cloth resists bending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ClothBend {
    None = 0,
    /// A spring across each pair of triangles: cheap, good for cloth that starts flat.
    #[default]
    Distance = 1,
    /// Keeps the angle between each pair of triangles: dearer, keeps a cloth's own folds.
    Dihedral = 2,
}

/// Long range attachments: no vertex goes further from the nearest held vertex than it was
/// at rest, which stops a cloth stretching under its own weight or a fast move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ClothTether {
    None = 0,
    /// The straight-line distance.
    Straight = 1,
    /// The distance along the cloth.
    #[default]
    Along = 2,
}

/// A new cloth: its vertices at rest (in its own space), its triangles, the joints its
/// vertices follow, and how it behaves. A cloth is a body: [`World::remove_body`] removes it.
#[derive(Debug, Clone)]
pub struct ClothSettings<'a> {
    /// Each vertex at rest.
    pub positions: &'a [[f32; 3]],
    /// One per vertex: 1 / its mass; 0 holds it where its joints put it.
    pub inv_masses: &'a [f32],
    pub faces: &'a [[u32; 3]],
    /// One per joint: takes a rest position into the joint's space (column by column).
    pub inv_binds: &'a [[f32; 16]],
    /// One per vertex (when there are joints): up to four joints, and how much each moves it
    /// (a weight of 0 ends the list).
    pub skin_joints: &'a [[u32; 4]],
    pub skin_weights: &'a [[f32; 4]],
    /// One per vertex: how far it may go from where its joints put it (negative: anywhere).
    pub max_distances: &'a [f32],
    /// One per vertex, or empty: how far behind its skinned place (against the surface's
    /// direction) it may go (negative: anywhere).
    pub back_stops: &'a [f32],
    /// Where the cloth's own space is in the world.
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub member: u32,
    pub collides: u32,
    /// Solver passes a step.
    pub iterations: u32,
    /// Jolt's compliances (the inverse of stiffness; 0 is rigid): along edges, across quads,
    /// and against bending.
    pub compliance: f32,
    pub shear_compliance: f32,
    pub bend_compliance: f32,
    pub bend: ClothBend,
    pub tether: ClothTether,
    /// How much longer than at rest a tether may get: 1.0 for not at all.
    pub tether_stretch: f32,
    pub back_stop_radius: f32,
    pub linear_damping: f32,
    pub max_velocity: f32,
    pub friction: f32,
    pub restitution: f32,
    pub gravity_scale: f32,
    /// How far vertices keep from what they touch.
    pub vertex_radius: f32,
}

impl Default for ClothSettings<'_> {
    fn default() -> Self {
        ClothSettings {
            positions: &[],
            inv_masses: &[],
            faces: &[],
            inv_binds: &[],
            skin_joints: &[],
            skin_weights: &[],
            max_distances: &[],
            back_stops: &[],
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            member: 1,
            collides: u32::MAX,
            iterations: 5,
            compliance: 0.0,
            shear_compliance: 0.0,
            bend_compliance: 1.0,
            bend: ClothBend::Distance,
            tether: ClothTether::Along,
            tether_stretch: 1.0,
            back_stop_radius: 40.0,
            linear_damping: 0.1,
            max_velocity: 500.0,
            friction: 0.2,
            restitution: 0.0,
            gravity_scale: 1.0,
            vertex_radius: 0.0,
        }
    }
}

fn made(raw: *mut RawShape, error: &[c_char]) -> Result<Shape, String> {
    if raw.is_null() {
        // SAFETY: the interface writes a nul-terminated message into the buffer (or leaves
        // it zeroed, which reads as empty).
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy().into_owned();
        return Err(if message.is_empty() { "Jolt couldn't make the shape".into() } else { message });
    }
    Ok(Shape(raw))
}

/// A collision shape. Bodies keep their own reference, so a shape can be dropped once its
/// bodies are made.
#[derive(Debug)]
pub struct Shape(*mut RawShape);

// SAFETY: Jolt's shapes are immutable and reference counted with atomics.
unsafe impl Send for Shape {}
unsafe impl Sync for Shape {}

impl Drop for Shape {
    fn drop(&mut self) {
        // SAFETY: made by the interface, released once.
        unsafe { zj_shape_release(self.0) }
    }
}

impl Shape {
    pub fn sphere(radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zj_shape_sphere(radius, density) }, &[0])
    }

    pub fn cuboid(half_size: [f32; 3], density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zj_shape_box(half_size[0], half_size[1], half_size[2], density) }, &[0])
    }

    /// Along Y: `half_length` is half the straight part.
    pub fn capsule(half_length: f32, radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zj_shape_capsule(half_length, radius, density) }, &[0])
    }

    /// Along Y.
    pub fn cylinder(half_height: f32, radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zj_shape_cylinder(half_height, radius, density) }, &[0])
    }

    pub fn convex_hull(points: &[[f32; 3]], density: f32) -> Result<Shape, String> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the pointer covers `points.len()` points of 3 floats; the error buffer's
        // length is given.
        let raw = unsafe { zj_shape_convex_hull(points.as_ptr().cast(), points.len() as u32, density, error.as_mut_ptr(), error.len() as u32) };
        made(raw, &error)
    }

    /// Triangles: three indices into `vertices` each.
    pub fn mesh(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Result<Shape, String> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the pointers cover the given counts; the error buffer's length is given.
        let raw = unsafe {
            zj_shape_mesh(vertices.as_ptr().cast(), vertices.len() as u32, triangles.as_ptr().cast(), triangles.len() as u32, error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }

    /// Ground from a grid of heights: `columns` samples along X by `rows` along Z, row after
    /// row (`heights[row * columns + column]`), centred in X and Z. `scale` is the distance
    /// between samples (X and Z) and what heights are multiplied by (Y). `holes` is empty, or
    /// one per sample: a hole takes away every triangle it's a corner of. Each square between
    /// four samples is split along the diagonal from (column, row) to (column + 1, row + 1).
    pub fn heightfield(heights: &[f32], holes: &[bool], columns: u32, rows: u32, scale: [f32; 3]) -> Result<Shape, String> {
        let samples = columns as usize * rows as usize;
        if columns < 2 || rows < 2 || heights.len() != samples || !(holes.is_empty() || holes.len() == samples) {
            return Err(format!("{columns} by {rows} samples need at least 2 a side, and that many heights (and holes, if any)"));
        }
        let holes = if holes.is_empty() { std::ptr::null() } else { holes.as_ptr().cast::<u8>() };
        let mut error = [0 as c_char; 256];
        // SAFETY: `heights` (and `holes`, when not null; a bool is a byte of 0 or 1) cover
        // `columns * rows` samples, checked above; the error buffer's length is given.
        let raw = unsafe {
            zj_shape_heightfield(heights.as_ptr(), holes, columns, rows, scale[0], scale[1], scale[2], error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }

    /// This shape, scaled.
    pub fn scaled(&self, scale: [f32; 3]) -> Shape {
        // SAFETY: a live shape in.
        Shape(unsafe { zj_shape_scaled(self.0, scale[0], scale[1], scale[2]) })
    }

    /// Several shapes as one, each placed at a position and rotation. A part's index is its
    /// `sub` in contacts and hits.
    pub fn compound(parts: &[(&Shape, [f32; 3], [f32; 4])]) -> Result<Shape, String> {
        let shapes: Vec<*const RawShape> = parts.iter().map(|(shape, ..)| shape.0.cast_const()).collect();
        let positions: Vec<f32> = parts.iter().flat_map(|(_, p, _)| *p).collect();
        let rotations: Vec<f32> = parts.iter().flat_map(|(.., r)| *r).collect();
        let mut error = [0 as c_char; 256];
        // SAFETY: the arrays hold `parts.len()` entries each; the shapes are alive.
        let raw = unsafe {
            zj_shape_compound(shapes.as_ptr(), positions.as_ptr(), rotations.as_ptr(), parts.len() as u32, error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }
}

/// A physics world: Jolt's physics system, with its own threads.
#[derive(Debug)]
pub struct World(*mut RawWorld);

// SAFETY: changes need `&mut World`; Jolt's queries (`&World`) are safe from several threads.
unsafe impl Send for World {}
unsafe impl Sync for World {}

impl Drop for World {
    fn drop(&mut self) {
        // SAFETY: made by the interface, destroyed once.
        unsafe { zj_world_destroy(self.0) }
    }
}

impl World {
    /// Joins two bodies (`body1` may be [`NO_BODY`]: the world). `None` if a body isn't there.
    pub fn add_joint(&mut self, body1: u32, body2: u32, settings: &JointSettings) -> Option<Joint> {
        // SAFETY: a live world and plain settings in.
        let raw = unsafe { zj_joint_add(self.0, body1, body2, settings) };
        (!raw.is_null()).then_some(Joint(raw))
    }

    /// Adds a character with this shape. Returns it and its inner body (the body queries and
    /// other bodies see).
    pub fn add_character(&mut self, shape: &Shape, settings: &CharacterSettings) -> (Character, u32) {
        let mut inner = NO_BODY;
        // SAFETY: a live world and shape, plain settings, and a place for the id.
        let raw = unsafe { zj_character_add(self.0, shape.0, settings, &mut inner) };
        (Character(raw), inner)
    }

    /// Removes a character made by this world, with its inner body.
    pub fn remove_character(&mut self, character: Character) {
        // SAFETY: made by this world, removed once (it's moved in).
        unsafe { zj_character_remove(self.0, character.0) }
    }

    pub fn set_character_position(&mut self, character: &Character, position: [f32; 3]) {
        // SAFETY: a live character and three floats.
        unsafe { zj_character_set_position(self.0, character.0, position.as_ptr()) }
    }

    /// Moves a character with `velocity` for `dt` seconds (between steps). `gravity` only
    /// pushes down on what it stands on.
    pub fn update_character(&mut self, character: &Character, dt: f32, velocity: [f32; 3], gravity: [f32; 3]) -> CharacterState {
        let mut out = CharacterState::default();
        // SAFETY: a live world and character, three floats each, and a place for the result.
        unsafe { zj_character_update(self.0, character.0, dt, velocity.as_ptr(), gravity.as_ptr(), &mut out) };
        out
    }

    /// Adds a cloth (one of Jolt's soft bodies). Returns its body, or what's wrong with the
    /// settings. Stepping the world moves it; [`World::skin_cloth`] says where its joints are.
    pub fn add_cloth(&mut self, settings: &ClothSettings) -> Result<u32, String> {
        let vertices = settings.positions.len();
        if settings.inv_masses.len() != vertices {
            return Err(format!("a cloth needs one inverse mass per vertex: {} for {vertices}", settings.inv_masses.len()));
        }
        let joints = settings.inv_binds.len();
        if joints > 0 && (settings.skin_joints.len() != vertices || settings.skin_weights.len() != vertices || settings.max_distances.len() != vertices) {
            return Err("a cloth with joints needs joints, weights and a max distance for every vertex".into());
        }
        if !settings.back_stops.is_empty() && settings.back_stops.len() != vertices {
            return Err("a cloth's back stops are one per vertex".into());
        }
        let raw = RawClothSettings {
            positions: settings.positions.as_ptr().cast(),
            inv_masses: settings.inv_masses.as_ptr(),
            faces: settings.faces.as_ptr().cast(),
            inv_binds: settings.inv_binds.as_ptr().cast(),
            skin_joints: settings.skin_joints.as_ptr().cast(),
            skin_weights: settings.skin_weights.as_ptr().cast(),
            max_distances: settings.max_distances.as_ptr(),
            back_stops: if settings.back_stops.is_empty() { std::ptr::null() } else { settings.back_stops.as_ptr() },
            vertex_count: vertices as u32,
            face_count: settings.faces.len() as u32,
            joint_count: joints as u32,
            position: settings.position,
            rotation: settings.rotation,
            member: settings.member,
            collides: settings.collides,
            iterations: settings.iterations,
            compliance: settings.compliance,
            shear_compliance: settings.shear_compliance,
            bend_compliance: settings.bend_compliance,
            lra_multiplier: settings.tether_stretch,
            back_stop_radius: settings.back_stop_radius,
            linear_damping: settings.linear_damping,
            max_velocity: settings.max_velocity,
            friction: settings.friction,
            restitution: settings.restitution,
            gravity_scale: settings.gravity_scale,
            vertex_radius: settings.vertex_radius,
            bend: settings.bend as u8,
            lra: settings.tether as u8,
        };
        let mut error = [0 as c_char; 256];
        // SAFETY: every array is as long as its count says (checked above), and the buffer
        // takes a message.
        let id = unsafe { zj_cloth_add(self.0, &raw, error.as_mut_ptr(), error.len() as u32) };
        if id == NO_BODY {
            // SAFETY: the interface wrote a nul-terminated message (or left it zeroed).
            let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy().into_owned();
            return Err(if message.is_empty() { "Jolt couldn't make the cloth".into() } else { message });
        }
        Ok(id)
    }

    /// How many vertices a cloth has (0 for a body that isn't one).
    pub fn cloth_vertex_count(&self, id: u32) -> usize {
        // SAFETY: a live world.
        unsafe { zj_cloth_vertex_count(self.0, id) as usize }
    }

    /// Says where a cloth's joints are now, in world space (column by column): its vertices
    /// follow them through the next step. `hard` puts every vertex where its joints say and
    /// stops it: for the first step, and after the cloth's owner jumped somewhere else.
    pub fn skin_cloth(&mut self, id: u32, joints: &[[f32; 16]], hard: bool) {
        // SAFETY: `joints` holds 16 numbers a joint.
        unsafe { zj_cloth_skin(self.0, id, joints.as_ptr().cast(), joints.len() as u32, u8::from(hard)) }
    }

    /// Reads every vertex's place and velocity, in world space, into the two lists.
    pub fn read_cloth(&self, id: u32, positions: &mut Vec<[f32; 3]>, velocities: &mut Vec<[f32; 3]>) {
        let count = self.cloth_vertex_count(id);
        positions.resize(count, [0.0; 3]);
        velocities.resize(count, [0.0; 3]);
        // SAFETY: both lists hold `count` vertices.
        unsafe { zj_cloth_read(self.0, id, positions.as_mut_ptr().cast(), velocities.as_mut_ptr().cast(), count as u32) };
    }

    /// Sets every vertex's velocity (held vertices keep theirs).
    pub fn set_cloth_velocities(&mut self, id: u32, velocities: &[[f32; 3]]) {
        // SAFETY: the list holds as many vertices as its length says.
        unsafe { zj_cloth_write(self.0, id, std::ptr::null(), velocities.as_ptr().cast(), velocities.len() as u32) }
    }

    /// Puts every vertex at a place in the world, at rest: a jump, not a move.
    pub fn set_cloth_positions(&mut self, id: u32, positions: &[[f32; 3]]) {
        let still = vec![[0.0f32; 3]; positions.len()];
        // SAFETY: both lists hold as many vertices as their length says.
        unsafe { zj_cloth_write(self.0, id, positions.as_ptr().cast(), still.as_ptr().cast(), positions.len() as u32) }
    }

    /// Puts every vertex of a cloth somewhere else, each keeping its velocity (the cloth is
    /// carried along, not thrown).
    pub fn carry_cloth(&mut self, id: u32, positions: &[[f32; 3]]) {
        // SAFETY: the list holds as many vertices as its length says.
        unsafe { zj_cloth_write(self.0, id, positions.as_ptr().cast(), std::ptr::null(), positions.len() as u32) }
    }

    /// Changes a living cloth: `max_distance_scale` multiplies every vertex's max distance (0
    /// holds the whole cloth on its joints).
    pub fn set_cloth(&mut self, id: u32, iterations: u32, linear_damping: f32, gravity_scale: f32, max_distance_scale: f32) {
        // SAFETY: a live world.
        unsafe { zj_cloth_set(self.0, id, iterations, linear_damping, gravity_scale, max_distance_scale) }
    }

    /// Stops stepping a cloth (`true`), or starts again. A cloth that isn't stepped stays as
    /// it is: put it on its joints with [`World::skin_cloth`] when it starts again.
    pub fn sleep_cloth(&mut self, id: u32, asleep: bool) {
        // SAFETY: a live world.
        unsafe { zj_cloth_sleep(self.0, id, u8::from(asleep)) }
    }

    /// Moves a whole cloth along, each vertex keeping its place in it.
    pub fn shift_cloth(&mut self, id: u32, by: [f32; 3]) {
        // SAFETY: three floats.
        unsafe { zj_cloth_shift(self.0, id, by.as_ptr()) }
    }

    /// Adds a shape only cloth collides with (a capsule along an arm). Move it every step with
    /// [`World::move_cloth_collider`]; [`World::remove_body`] removes it.
    pub fn add_cloth_collider(&mut self, shape: &Shape, position: [f32; 3], rotation: [f32; 4], friction: f32) -> u32 {
        // SAFETY: a live world and shape, three and four floats.
        unsafe { zj_cloth_collider_add(self.0, shape.0, position.as_ptr(), rotation.as_ptr(), friction) }
    }

    /// Where a cloth collider is by the end of the next step of `dt` seconds, so cloth feels
    /// how fast it moves; a `dt` of 0 puts it there at once.
    pub fn move_cloth_collider(&mut self, id: u32, position: [f32; 3], rotation: [f32; 4], dt: f32) {
        // SAFETY: three and four floats.
        unsafe { zj_cloth_collider_move(self.0, id, position.as_ptr(), rotation.as_ptr(), dt) }
    }

    /// Whether two bodies leave each other alone (a cape and the body of the one wearing it).
    pub fn ignore_pair(&mut self, body1: u32, body2: u32, ignore: bool) {
        // SAFETY: a live world.
        unsafe { zj_ignore_pair(self.0, body1, body2, u8::from(ignore)) }
    }

    /// Removes a joint made by this world.
    pub fn remove_joint(&mut self, joint: Joint) {
        // SAFETY: the joint was made by this world and is removed once (it's moved in).
        unsafe { zj_joint_remove(self.0, joint.0) }
    }

    /// A world for up to `max_bodies` bodies, stepping on `threads` threads of its own.
    pub fn new(max_bodies: u32, threads: u32) -> World {
        // SAFETY: plain numbers in.
        World(unsafe { zj_world_create(max_bodies, threads) })
    }

    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        // SAFETY: a live world.
        unsafe { zj_world_set_gravity(self.0, gravity[0], gravity[1], gravity[2]) }
    }

    /// Rebuilds the broad phase's tree: after adding many bodies at once.
    pub fn optimize(&mut self) {
        // SAFETY: a live world.
        unsafe { zj_world_optimize(self.0) }
    }

    /// One step of `dt` seconds. Returns Jolt's error flags (0 when all went well).
    pub fn step(&mut self, dt: f32) -> u32 {
        // SAFETY: a live world.
        unsafe { zj_world_step(self.0, dt) }
    }

    /// Contacts that started or ended since the last call, in a fixed order.
    pub fn contact_events(&mut self) -> Vec<ContactEvent> {
        let mut all = Vec::new();
        let mut buffer = [ContactEvent::default(); 256];
        loop {
            // SAFETY: the buffer holds `capacity` events.
            let n = unsafe { zj_world_contact_events(self.0, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
            all.extend_from_slice(&buffer[..n]);
            if n < buffer.len() {
                return all;
            }
        }
    }

    /// Adds a body. Returns its id, or [`NO_BODY`] when the world is full.
    pub fn add_body(&mut self, shape: &Shape, settings: &BodySettings) -> u32 {
        // SAFETY: a live world and shape; the settings match the C structure.
        unsafe { zj_body_add(self.0, shape.0, settings) }
    }

    pub fn remove_body(&mut self, id: u32) {
        // SAFETY: a live world; ids come from add_body.
        unsafe { zj_body_remove(self.0, id) }
    }

    pub fn set_transform(&mut self, id: u32, position: [f32; 3], rotation: [f32; 4]) {
        // SAFETY: arrays of 3 and 4 floats.
        unsafe { zj_body_set_transform(self.0, id, position.as_ptr(), rotation.as_ptr()) }
    }

    pub fn set_velocity(&mut self, id: u32, linear: [f32; 3], angular: [f32; 3]) {
        // SAFETY: arrays of 3 floats.
        unsafe { zj_body_set_velocity(self.0, id, linear.as_ptr(), angular.as_ptr()) }
    }

    /// A force and torque for the next step only.
    pub fn add_force(&mut self, id: u32, force: [f32; 3], torque: [f32; 3]) {
        // SAFETY: arrays of 3 floats.
        unsafe { zj_body_add_force(self.0, id, force.as_ptr(), torque.as_ptr()) }
    }

    /// An impulse at a point in the world (`None`: the centre of mass), and an angular one.
    pub fn add_impulse(&mut self, id: u32, impulse: [f32; 3], at: Option<[f32; 3]>, angular: [f32; 3]) {
        let point = at.unwrap_or_default();
        let point_ptr = if at.is_some() { point.as_ptr() } else { std::ptr::null() };
        // SAFETY: arrays of 3 floats, or null for the point.
        unsafe { zj_body_add_impulse(self.0, id, impulse.as_ptr(), point_ptr, angular.as_ptr()) }
    }

    /// Position, rotation, linear and angular velocity.
    pub fn state(&self, id: u32) -> ([f32; 3], [f32; 4], [f32; 3], [f32; 3]) {
        let (mut p, mut r, mut l, mut a) = ([0.0; 3], [0.0; 4], [0.0; 3], [0.0; 3]);
        // SAFETY: arrays of the sizes the interface writes.
        unsafe { zj_body_state(self.0, id, p.as_mut_ptr(), r.as_mut_ptr(), l.as_mut_ptr(), a.as_mut_ptr()) };
        (p, r, l, a)
    }

    /// The first hit along `direction` (whose length is how far to look).
    pub fn cast_ray(&self, origin: [f32; 3], direction: [f32; 3], filter: &Filter) -> Option<Hit> {
        let raw = filter.raw();
        let mut hit = Hit::default();
        // SAFETY: arrays of 3 floats; the filter's list outlives the call.
        unsafe { zj_cast_ray(self.0, origin.as_ptr(), direction.as_ptr(), &raw, &mut hit) }.then_some(hit)
    }

    /// Every hit, nearest first.
    pub fn cast_ray_all(&self, origin: [f32; 3], direction: [f32; 3], filter: &Filter) -> Vec<Hit> {
        let raw = filter.raw();
        let mut hits = vec![Hit::default(); 64];
        loop {
            // SAFETY: the buffer holds `capacity` hits.
            let n = unsafe { zj_cast_ray_all(self.0, origin.as_ptr(), direction.as_ptr(), &raw, hits.as_mut_ptr(), hits.len() as u32) } as usize;
            if n <= hits.len() {
                hits.truncate(n);
                return hits;
            }
            hits = vec![Hit::default(); n];
        }
    }

    /// The first hit of a shape moved along `direction` (whose length is how far).
    pub fn cast_shape(&self, shape: &Shape, position: [f32; 3], rotation: [f32; 4], direction: [f32; 3], filter: &Filter) -> Option<Hit> {
        let raw = filter.raw();
        let mut hit = Hit::default();
        // SAFETY: a live shape; arrays of 3 and 4 floats.
        unsafe { zj_cast_shape(self.0, shape.0, position.as_ptr(), rotation.as_ptr(), direction.as_ptr(), &raw, &mut hit) }.then_some(hit)
    }

    /// What overlaps a shape placed there.
    pub fn overlaps(&self, shape: &Shape, position: [f32; 3], rotation: [f32; 4], filter: &Filter) -> Vec<Hit> {
        let raw = filter.raw();
        let mut hits = vec![Hit::default(); 64];
        loop {
            // SAFETY: the buffer holds `capacity` hits.
            let n = unsafe { zj_overlaps(self.0, shape.0, position.as_ptr(), rotation.as_ptr(), &raw, hits.as_mut_ptr(), hits.len() as u32) } as usize;
            if n <= hits.len() {
                hits.truncate(n);
                return hits;
            }
            hits = vec![Hit::default(); n];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ball_falls_onto_a_floor() {
        let mut world = World::new(1024, 2);
        world.set_gravity([0.0, -9.81, 0.0]);
        let floor = Shape::cuboid([5.0, 0.5, 5.0], 1.0).unwrap();
        let ball = Shape::sphere(0.5, 1.0).unwrap();
        let floor_id = world.add_body(&floor, &BodySettings { position: [0.0, -0.5, 0.0], motion: Motion::Static, ..Default::default() });
        let ball_id = world.add_body(&ball, &BodySettings { position: [0.0, 3.0, 0.0], ..Default::default() });
        assert_ne!(ball_id, NO_BODY);
        let mut events = Vec::new();
        for _ in 0..180 {
            assert_eq!(world.step(1.0 / 60.0), 0);
            events.extend(world.contact_events());
        }
        let (position, ..) = world.state(ball_id);
        assert!((position[1] - 0.5).abs() < 0.05, "the ball rests on the floor: {position:?}");
        assert!(events.iter().any(|e| e.added == 1 && [e.body1, e.body2].contains(&floor_id)), "{events:?}");
        let hit = world.cast_ray([0.0, 10.0, 0.0], [0.0, -100.0, 0.0], &Filter { layers: u32::MAX, ..Default::default() }).unwrap();
        assert_eq!(hit.body, ball_id);
        assert!((hit.distance - 9.0).abs() < 0.05, "{hit:?}");
        assert!(Shape::convex_hull(&[[0.0; 3], [1.0, 0.0, 0.0]], 1.0).is_err(), "two points make no hull");
    }

    /// A square sheet of `n` by `n` vertices `size` across, lying flat at height 0 around the
    /// origin, row after row along Z.
    fn sheet(n: u32, size: f32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let step = size / (n - 1) as f32;
        let positions = (0..n * n).map(|i| [(i % n) as f32 * step - size / 2.0, 0.0, (i / n) as f32 * step - size / 2.0]).collect();
        let mut faces = Vec::new();
        for row in 0..n - 1 {
            for column in 0..n - 1 {
                let at = row * n + column;
                faces.push([at, at + n, at + n + 1]);
                faces.push([at, at + n + 1, at + 1]);
            }
        }
        (positions, faces)
    }

    const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

    fn moved_to(x: f32, y: f32, z: f32) -> [f32; 16] {
        let mut joint = IDENTITY;
        joint[12..15].copy_from_slice(&[x, y, z]);
        joint
    }

    #[test]
    fn a_cloth_hangs_from_its_held_edge_and_follows_it() {
        let mut world = World::new(1024, 2);
        world.set_gravity([0.0, -9.81, 0.0]);
        let n = 9;
        let (positions, faces) = sheet(n, 2.0);
        // The first row is held; the rest is free.
        let held = |i: usize| i < n as usize;
        let count = positions.len();
        let inv_masses: Vec<f32> = (0..count).map(|i| if held(i) { 0.0 } else { 1.0 }).collect();
        let max_distances: Vec<f32> = (0..count).map(|i| if held(i) { 0.0 } else { -1.0 }).collect();
        let settings = ClothSettings {
            positions: &positions,
            inv_masses: &inv_masses,
            faces: &faces,
            inv_binds: &[IDENTITY],
            skin_joints: &vec![[0; 4]; count],
            skin_weights: &vec![[1.0, 0.0, 0.0, 0.0]; count],
            max_distances: &max_distances,
            position: [0.0, 5.0, 0.0],
            // Heavy air, so it stops swinging within the test.
            linear_damping: 2.0,
            ..Default::default()
        };
        let cloth = world.add_cloth(&settings).unwrap();
        assert_eq!(world.cloth_vertex_count(cloth), count);
        world.skin_cloth(cloth, &[moved_to(0.0, 5.0, 0.0)], true);
        let (mut places, mut speeds) = (Vec::new(), Vec::new());
        for _ in 0..480 {
            world.skin_cloth(cloth, &[moved_to(0.0, 5.0, 0.0)], false);
            assert_eq!(world.step(1.0 / 60.0), 0);
        }
        world.read_cloth(cloth, &mut places, &mut speeds);
        // The held row stayed; the far row hangs below it, about the sheet's length down.
        assert!((places[0][1] - 5.0).abs() < 1e-3 && (places[0][2] + 1.0).abs() < 1e-3, "{:?}", places[0]);
        let far = places[count - 1];
        assert!(far[1] < 3.3 && far[1] > 2.7, "the free edge hangs about 2 m below: {far:?}");
        let fastest = speeds.iter().map(|v| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()).fold(0.0, f32::max);
        assert!(fastest < 0.5, "it has settled: {fastest}");
        // Moving the joint carries the held row along, and the rest follows.
        for step in 0..120 {
            world.skin_cloth(cloth, &[moved_to(step as f32 / 60.0, 5.0, 0.0)], false);
            world.step(1.0 / 60.0);
        }
        world.read_cloth(cloth, &mut places, &mut speeds);
        assert!((places[0][0] - (-1.0 + 119.0 / 60.0)).abs() < 1e-2, "{:?}", places[0]);
        assert!(places[count - 1][0] > 0.0, "the free edge came along: {:?}", places[count - 1]);
        // A hard skin puts it back and stops it.
        world.skin_cloth(cloth, &[moved_to(0.0, 5.0, 0.0)], true);
        world.read_cloth(cloth, &mut places, &mut speeds);
        assert!((places[count - 1][1] - 5.0).abs() < 1e-3 && speeds[count - 1] == [0.0; 3], "{:?}", places[count - 1]);
        world.remove_body(cloth);
        assert_eq!(world.cloth_vertex_count(cloth), 0);
    }

    #[test]
    fn a_cloth_drapes_over_what_it_meets_and_rays_pass_through_it() {
        let mut world = World::new(1024, 2);
        world.set_gravity([0.0, -9.81, 0.0]);
        let (positions, faces) = sheet(13, 2.0);
        let count = positions.len();
        let free = ClothSettings {
            positions: &positions,
            inv_masses: &vec![1.0; count],
            faces: &faces,
            position: [0.0, 2.0, 0.0],
            vertex_radius: 0.02,
            ..Default::default()
        };
        // One cloth falls onto a ball every body meets, another onto a cloth-only collider.
        let ball = Shape::sphere(0.5, 1.0).unwrap();
        let ball_id = world.add_body(&ball, &BodySettings { position: [0.0, 1.0, 0.0], motion: Motion::Static, ..Default::default() });
        let over_ball = world.add_cloth(&free).unwrap();
        let collider = world.add_cloth_collider(&ball, [10.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], 0.5);
        let over_collider = world.add_cloth(&ClothSettings { position: [10.0, 2.0, 0.0], collides: 0, ..free.clone() }).unwrap();
        // A third one's masks say it meets nothing, and it leaves the ball alone by pair too.
        let through = world.add_cloth(&ClothSettings { position: [0.0, 2.5, 0.0], ..free.clone() }).unwrap();
        world.ignore_pair(through, ball_id, true);
        for _ in 0..90 {
            world.move_cloth_collider(collider, [10.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], 1.0 / 60.0);
            world.step(1.0 / 60.0);
        }
        let (mut places, mut speeds) = (Vec::new(), Vec::new());
        let middle = count / 2;
        world.read_cloth(over_ball, &mut places, &mut speeds);
        assert!(places[middle][1] > 1.45 && places[0][1] < 1.3, "draped over the ball: {:?} {:?}", places[middle], places[0]);
        world.read_cloth(over_collider, &mut places, &mut speeds);
        assert!(places[middle][1] > 1.45 && places[0][1] < 1.3, "draped over the cloth collider: {:?} {:?}", places[middle], places[0]);
        world.read_cloth(through, &mut places, &mut speeds);
        assert!(places[middle][1] < 0.0, "fell through the ball it ignores: {:?}", places[middle]);
        // Rays and overlaps see the ball, never cloth or cloth colliders.
        let all = Filter { layers: u32::MAX, ..Default::default() };
        assert_eq!(world.cast_ray([0.0, 10.0, 0.0], [0.0, -100.0, 0.0], &all).map(|hit| hit.body), Some(ball_id));
        assert!(world.cast_ray([10.0, 10.0, 0.0], [0.0, -100.0, 0.0], &all).is_none());
    }
}
