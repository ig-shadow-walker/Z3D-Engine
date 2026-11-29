//! NVIDIA PhysX for z3d: the declarations of z3d's C interface to PhysX
//! (`wrapper/z3d_physx.cpp`, the same interface as z3d's Jolt one), and safe Rust types over
//! them: [`World`] and [`Shape`].
//!
//! Positions and directions are `[f32; 3]`, rotations `[f32; 4]` (x, y, z, w). Bodies are
//! ids z3d's interface gives them; [`NO_BODY`] means none.

use std::ffi::{CStr, c_char};

/// An id that's no body.
pub const NO_BODY: u32 = u32::MAX;

/// Whether this build of PhysX can run physics on an NVIDIA graphics card at all: Windows PCs
/// with x86-64 processors. Everywhere else PhysX is built for the CPU only.
pub const GPU_SUPPORT: bool = cfg!(z3d_physx_gpu);

/// The NVIDIA graphics card physics can run on here, by name; `None` when there's none
/// (no NVIDIA card or driver, NVIDIA's GPU library `PhysXGpu_64.dll` isn't with the game, or
/// this build is CPU-only). Asking starts PhysX and, the first time, tries the card.
pub fn gpu_name() -> Option<String> {
    let mut name = [0 as c_char; 128];
    // SAFETY: the buffer's own length goes with it; PhysX's interface ends the text with 0.
    let len = unsafe { zp_gpu_name(name.as_mut_ptr(), name.len() as u32) };
    // SAFETY: as above.
    (len > 0).then(|| unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned())
}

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
    /// Radians for hinges (the limits must include 0, the starting angle); length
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
    fn zp_shape_sphere(radius: f32, density: f32) -> *mut RawShape;
    fn zp_shape_box(hx: f32, hy: f32, hz: f32, density: f32) -> *mut RawShape;
    fn zp_shape_capsule(half_length: f32, radius: f32, density: f32) -> *mut RawShape;
    fn zp_shape_cylinder(half_height: f32, radius: f32, density: f32) -> *mut RawShape;
    fn zp_shape_convex_hull(points: *const f32, count: u32, density: f32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zp_shape_mesh(vertices: *const f32, vertex_count: u32, triangles: *const u32, triangle_count: u32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zp_shape_heightfield(heights: *const f32, holes: *const u8, columns: u32, rows: u32, sx: f32, sy: f32, sz: f32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zp_shape_scaled(shape: *const RawShape, sx: f32, sy: f32, sz: f32) -> *mut RawShape;
    fn zp_shape_compound(shapes: *const *const RawShape, positions: *const f32, rotations: *const f32, count: u32, error: *mut c_char, error_len: u32) -> *mut RawShape;
    fn zp_shape_release(shape: *mut RawShape);

    fn zp_world_create(max_bodies: u32, threads: u32) -> *mut RawWorld;
    fn zp_world_create_on(max_bodies: u32, threads: u32, gpu: u8) -> *mut RawWorld;
    fn zp_world_on_gpu(world: *const RawWorld) -> u8;
    fn zp_gpu_name(out: *mut c_char, out_len: u32) -> u32;
    fn zp_world_destroy(world: *mut RawWorld);
    fn zp_world_set_gravity(world: *mut RawWorld, x: f32, y: f32, z: f32);
    fn zp_world_optimize(world: *mut RawWorld);
    fn zp_world_step(world: *mut RawWorld, dt: f32) -> u32;
    fn zp_world_contact_events(world: *mut RawWorld, out: *mut ContactEvent, capacity: u32) -> u32;

    fn zp_body_add(world: *mut RawWorld, shape: *const RawShape, settings: *const BodySettings) -> u32;
    fn zp_body_remove(world: *mut RawWorld, id: u32);
    fn zp_body_set_transform(world: *mut RawWorld, id: u32, position: *const f32, rotation: *const f32);
    fn zp_body_set_velocity(world: *mut RawWorld, id: u32, linear: *const f32, angular: *const f32);
    fn zp_body_add_force(world: *mut RawWorld, id: u32, force: *const f32, torque: *const f32);
    fn zp_body_add_impulse(world: *mut RawWorld, id: u32, impulse: *const f32, point: *const f32, angular: *const f32);
    fn zp_body_state(world: *mut RawWorld, id: u32, position: *mut f32, rotation: *mut f32, linear: *mut f32, angular: *mut f32);

    fn zp_cast_ray(world: *mut RawWorld, origin: *const f32, direction: *const f32, filter: *const RawFilter, hit: *mut Hit) -> bool;
    fn zp_cast_ray_all(world: *mut RawWorld, origin: *const f32, direction: *const f32, filter: *const RawFilter, out: *mut Hit, capacity: u32) -> u32;
    fn zp_cast_shape(world: *mut RawWorld, shape: *const RawShape, position: *const f32, rotation: *const f32, direction: *const f32, filter: *const RawFilter, hit: *mut Hit) -> bool;
    fn zp_character_add(world: *mut RawWorld, shape: *const RawShape, settings: *const CharacterSettings, inner_body: *mut u32) -> *mut RawCharacter;
    fn zp_character_remove(world: *mut RawWorld, character: *mut RawCharacter);
    fn zp_character_set_position(world: *mut RawWorld, character: *mut RawCharacter, position: *const f32);
    fn zp_character_update(world: *mut RawWorld, character: *mut RawCharacter, dt: f32, velocity: *const f32, gravity: *const f32, out: *mut CharacterState);
    fn zp_joint_add(world: *mut RawWorld, body1: u32, body2: u32, settings: *const JointSettings) -> *mut RawJoint;
    fn zp_joint_remove(world: *mut RawWorld, joint: *mut RawJoint);
    fn zp_overlaps(world: *mut RawWorld, shape: *const RawShape, position: *const f32, rotation: *const f32, filter: *const RawFilter, out: *mut Hit, capacity: u32) -> u32;
}

fn made(raw: *mut RawShape, error: &[c_char]) -> Result<Shape, String> {
    if raw.is_null() {
        // SAFETY: the interface writes a nul-terminated message into the buffer (or leaves
        // it zeroed, which reads as empty).
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy().into_owned();
        return Err(if message.is_empty() { "PhysX couldn't make the shape".into() } else { message });
    }
    Ok(Shape(raw))
}

/// A collision shape. Bodies keep their own reference, so a shape can be dropped once its
/// bodies are made.
#[derive(Debug)]
pub struct Shape(*mut RawShape);

// SAFETY: shapes are immutable once made; the interface counts their references atomically.
unsafe impl Send for Shape {}
unsafe impl Sync for Shape {}

impl Drop for Shape {
    fn drop(&mut self) {
        // SAFETY: made by the interface, released once.
        unsafe { zp_shape_release(self.0) }
    }
}

impl Shape {
    pub fn sphere(radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zp_shape_sphere(radius, density) }, &[0])
    }

    pub fn cuboid(half_size: [f32; 3], density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zp_shape_box(half_size[0], half_size[1], half_size[2], density) }, &[0])
    }

    /// Along Y: `half_length` is half the straight part.
    pub fn capsule(half_length: f32, radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zp_shape_capsule(half_length, radius, density) }, &[0])
    }

    /// Along Y.
    pub fn cylinder(half_height: f32, radius: f32, density: f32) -> Result<Shape, String> {
        // SAFETY: plain numbers in.
        made(unsafe { zp_shape_cylinder(half_height, radius, density) }, &[0])
    }

    pub fn convex_hull(points: &[[f32; 3]], density: f32) -> Result<Shape, String> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the pointer covers `points.len()` points of 3 floats; the error buffer's
        // length is given.
        let raw = unsafe { zp_shape_convex_hull(points.as_ptr().cast(), points.len() as u32, density, error.as_mut_ptr(), error.len() as u32) };
        made(raw, &error)
    }

    /// Triangles: three indices into `vertices` each.
    pub fn mesh(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Result<Shape, String> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the pointers cover the given counts; the error buffer's length is given.
        let raw = unsafe {
            zp_shape_mesh(vertices.as_ptr().cast(), vertices.len() as u32, triangles.as_ptr().cast(), triangles.len() as u32, error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }

    /// Ground from a grid of heights: `columns` samples along X by `rows` along Z, row after
    /// row (`heights[row * columns + column]`), centred in X and Z. `scale` is the distance
    /// between samples (X and Z) and what heights are multiplied by (Y). `holes` is empty, or
    /// one per sample: a hole takes away every triangle it's a corner of. Each square between
    /// four samples is split along the diagonal from (column, row) to (column + 1, row + 1).
    /// PhysX keeps heights as 16-bit steps: each is within a 65535th of the height range.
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
            zp_shape_heightfield(heights.as_ptr(), holes, columns, rows, scale[0], scale[1], scale[2], error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }

    /// This shape, scaled.
    pub fn scaled(&self, scale: [f32; 3]) -> Shape {
        // SAFETY: a live shape in.
        Shape(unsafe { zp_shape_scaled(self.0, scale[0], scale[1], scale[2]) })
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
            zp_shape_compound(shapes.as_ptr(), positions.as_ptr(), rotations.as_ptr(), parts.len() as u32, error.as_mut_ptr(), error.len() as u32)
        };
        made(raw, &error)
    }
}

/// A physics world: a PhysX scene, with its own threads.
#[derive(Debug)]
pub struct World(*mut RawWorld);

// SAFETY: changes need `&mut World`; PhysX's scene queries (`&World`) are safe from several threads.
unsafe impl Send for World {}
unsafe impl Sync for World {}

impl Drop for World {
    fn drop(&mut self) {
        // SAFETY: made by the interface, destroyed once.
        unsafe { zp_world_destroy(self.0) }
    }
}

impl World {
    /// Joins two bodies (`body1` may be [`NO_BODY`]: the world). `None` if a body isn't there.
    pub fn add_joint(&mut self, body1: u32, body2: u32, settings: &JointSettings) -> Option<Joint> {
        // SAFETY: a live world and plain settings in.
        let raw = unsafe { zp_joint_add(self.0, body1, body2, settings) };
        (!raw.is_null()).then_some(Joint(raw))
    }

    /// Adds a character with this shape. Returns it and its inner body (the body queries and
    /// other bodies see).
    pub fn add_character(&mut self, shape: &Shape, settings: &CharacterSettings) -> (Character, u32) {
        let mut inner = NO_BODY;
        // SAFETY: a live world and shape, plain settings, and a place for the id.
        let raw = unsafe { zp_character_add(self.0, shape.0, settings, &mut inner) };
        (Character(raw), inner)
    }

    /// Removes a character made by this world, with its inner body.
    pub fn remove_character(&mut self, character: Character) {
        // SAFETY: made by this world, removed once (it's moved in).
        unsafe { zp_character_remove(self.0, character.0) }
    }

    pub fn set_character_position(&mut self, character: &Character, position: [f32; 3]) {
        // SAFETY: a live character and three floats.
        unsafe { zp_character_set_position(self.0, character.0, position.as_ptr()) }
    }

    /// Moves a character with `velocity` for `dt` seconds (between steps). `gravity` only
    /// pushes down on what it stands on.
    pub fn update_character(&mut self, character: &Character, dt: f32, velocity: [f32; 3], gravity: [f32; 3]) -> CharacterState {
        let mut out = CharacterState::default();
        // SAFETY: a live world and character, three floats each, and a place for the result.
        unsafe { zp_character_update(self.0, character.0, dt, velocity.as_ptr(), gravity.as_ptr(), &mut out) };
        out
    }

    /// Removes a joint made by this world.
    pub fn remove_joint(&mut self, joint: Joint) {
        // SAFETY: the joint was made by this world and is removed once (it's moved in).
        unsafe { zp_joint_remove(self.0, joint.0) }
    }

    /// A world for up to `max_bodies` bodies, stepping on `threads` threads of its own.
    pub fn new(max_bodies: u32, threads: u32) -> World {
        // SAFETY: plain numbers in.
        World(unsafe { zp_world_create(max_bodies, threads) })
    }

    /// A world whose bodies are simulated on an NVIDIA graphics card when `gpu` is true and
    /// this computer has one that can (see [`GPU_SUPPORT`] and [`gpu_name`]); otherwise on the
    /// CPU, as [`World::new`]. [`World::on_gpu`] says which it got.
    pub fn new_on(max_bodies: u32, threads: u32, gpu: bool) -> World {
        // SAFETY: plain numbers in.
        World(unsafe { zp_world_create_on(max_bodies, threads, u8::from(gpu)) })
    }

    /// Whether this world's bodies are simulated on the graphics card.
    pub fn on_gpu(&self) -> bool {
        // SAFETY: the world is alive as long as `self`.
        unsafe { zp_world_on_gpu(self.0) != 0 }
    }

    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        // SAFETY: a live world.
        unsafe { zp_world_set_gravity(self.0, gravity[0], gravity[1], gravity[2]) }
    }

    /// Rebuilds the broad phase's tree: after adding many bodies at once.
    pub fn optimize(&mut self) {
        // SAFETY: a live world.
        unsafe { zp_world_optimize(self.0) }
    }

    /// One step of `dt` seconds. Returns error flags (0 when all went well).
    pub fn step(&mut self, dt: f32) -> u32 {
        // SAFETY: a live world.
        unsafe { zp_world_step(self.0, dt) }
    }

    /// Contacts that started or ended since the last call, in a fixed order.
    pub fn contact_events(&mut self) -> Vec<ContactEvent> {
        let mut all = Vec::new();
        let mut buffer = [ContactEvent::default(); 256];
        loop {
            // SAFETY: the buffer holds `capacity` events.
            let n = unsafe { zp_world_contact_events(self.0, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
            all.extend_from_slice(&buffer[..n]);
            if n < buffer.len() {
                return all;
            }
        }
    }

    /// Adds a body. Returns its id, or [`NO_BODY`] when the world is full.
    pub fn add_body(&mut self, shape: &Shape, settings: &BodySettings) -> u32 {
        // SAFETY: a live world and shape; the settings match the C structure.
        unsafe { zp_body_add(self.0, shape.0, settings) }
    }

    pub fn remove_body(&mut self, id: u32) {
        // SAFETY: a live world; ids come from add_body.
        unsafe { zp_body_remove(self.0, id) }
    }

    pub fn set_transform(&mut self, id: u32, position: [f32; 3], rotation: [f32; 4]) {
        // SAFETY: arrays of 3 and 4 floats.
        unsafe { zp_body_set_transform(self.0, id, position.as_ptr(), rotation.as_ptr()) }
    }

    pub fn set_velocity(&mut self, id: u32, linear: [f32; 3], angular: [f32; 3]) {
        // SAFETY: arrays of 3 floats.
        unsafe { zp_body_set_velocity(self.0, id, linear.as_ptr(), angular.as_ptr()) }
    }

    /// A force and torque for the next step only.
    pub fn add_force(&mut self, id: u32, force: [f32; 3], torque: [f32; 3]) {
        // SAFETY: arrays of 3 floats.
        unsafe { zp_body_add_force(self.0, id, force.as_ptr(), torque.as_ptr()) }
    }

    /// An impulse at a point in the world (`None`: the centre of mass), and an angular one.
    pub fn add_impulse(&mut self, id: u32, impulse: [f32; 3], at: Option<[f32; 3]>, angular: [f32; 3]) {
        let point = at.unwrap_or_default();
        let point_ptr = if at.is_some() { point.as_ptr() } else { std::ptr::null() };
        // SAFETY: arrays of 3 floats, or null for the point.
        unsafe { zp_body_add_impulse(self.0, id, impulse.as_ptr(), point_ptr, angular.as_ptr()) }
    }

    /// Position, rotation, linear and angular velocity.
    pub fn state(&self, id: u32) -> ([f32; 3], [f32; 4], [f32; 3], [f32; 3]) {
        let (mut p, mut r, mut l, mut a) = ([0.0; 3], [0.0; 4], [0.0; 3], [0.0; 3]);
        // SAFETY: arrays of the sizes the interface writes.
        unsafe { zp_body_state(self.0, id, p.as_mut_ptr(), r.as_mut_ptr(), l.as_mut_ptr(), a.as_mut_ptr()) };
        (p, r, l, a)
    }

    /// The first hit along `direction` (whose length is how far to look).
    pub fn cast_ray(&self, origin: [f32; 3], direction: [f32; 3], filter: &Filter) -> Option<Hit> {
        let raw = filter.raw();
        let mut hit = Hit::default();
        // SAFETY: arrays of 3 floats; the filter's list outlives the call.
        unsafe { zp_cast_ray(self.0, origin.as_ptr(), direction.as_ptr(), &raw, &mut hit) }.then_some(hit)
    }

    /// Every hit, nearest first.
    pub fn cast_ray_all(&self, origin: [f32; 3], direction: [f32; 3], filter: &Filter) -> Vec<Hit> {
        let raw = filter.raw();
        let mut hits = vec![Hit::default(); 64];
        loop {
            // SAFETY: the buffer holds `capacity` hits.
            let n = unsafe { zp_cast_ray_all(self.0, origin.as_ptr(), direction.as_ptr(), &raw, hits.as_mut_ptr(), hits.len() as u32) } as usize;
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
        unsafe { zp_cast_shape(self.0, shape.0, position.as_ptr(), rotation.as_ptr(), direction.as_ptr(), &raw, &mut hit) }.then_some(hit)
    }

    /// What overlaps a shape placed there.
    pub fn overlaps(&self, shape: &Shape, position: [f32; 3], rotation: [f32; 4], filter: &Filter) -> Vec<Hit> {
        let raw = filter.raw();
        let mut hits = vec![Hit::default(); 64];
        loop {
            // SAFETY: the buffer holds `capacity` hits.
            let n = unsafe { zp_overlaps(self.0, shape.0, position.as_ptr(), rotation.as_ptr(), &raw, hits.as_mut_ptr(), hits.len() as u32) } as usize;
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
}
