//! Cloth on the graphics card: runs `solver.wesl` (the passes of [`Solver::run`], see
//! solver.rs) as compute shaders.
//!
//! Each cloth has its own buffers. A step writes what changed (the joints' places, the
//! colliders, the step's numbers), runs the passes, and copies the particles' places into a
//! buffer the CPU reads a frame or two later: that is what the cloth is drawn from and what
//! it reports. Nothing waits for the graphics card.
//!
//! [`Solver::run`]: super::solver::Solver::run

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::math::{Affine3A, Vec3};
use bevy::prelude::Resource;
use bevy::render::render_resource::{
    BindGroup, BindGroupEntry, BindGroupLayout, BindGroupLayoutEntry, BindingResource, BindingType, Buffer, BufferBinding, BufferBindingType, BufferDescriptor, BufferSize, BufferUsages,
    CommandEncoderDescriptor, ComputePassDescriptor, ComputePipeline, MapMode, PipelineCompilationOptions, PipelineLayoutDescriptor, PollType, RawComputePipelineDescriptor, ShaderModuleDescriptor,
    ShaderSource, ShaderStages,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};

use super::colliders::Shape;
use super::model::ClothModel;
use super::solver::{Constraints, Job, NEAR_MOST, grid_cells};

/// The shader, as both engines run it.
pub const SHADER: &str = include_str!("solver.wesl");

/// Colliders a cloth on the GPU can have (the shader's list is this long).
pub const MAX_COLLIDERS: usize = 64;

/// Particles a pass's group works on (the shader's `@workgroup_size`).
const GROUP: u32 = 64;
/// Bytes of the shader's `Params`, `Stage` and `Collider`.
const PARAMS_SIZE: u64 = 208;
const STAGE_SIZE: u64 = 16;
const COLLIDER_SIZE: usize = 48;
/// The stage of passes that need none, of a step's first small step, and of its last.
const STAGE_PLAIN: u32 = 0;
const STAGE_FIRST: u32 = 1;
const STAGE_LAST: u32 = 2;
/// Read-backs that can be on their way at once (a step with all of them busy isn't read).
const STAGING: usize = 4;

const BEGIN: usize = 0;
const AIR: usize = 1;
const INTEGRATE: usize = 2;
const FOLD: usize = 3;
const JOINT: usize = 4;
const EDGE: usize = 5;
const FINISH: usize = 6;
const GRID_CLEAR: usize = 7;
const GRID_FILL: usize = 8;
const GRID_FIND: usize = 9;
const REPEL: usize = 10;
const REPEL_APPLY: usize = 11;
const ENTRY_POINTS: [&str; 12] = ["begin", "air", "integrate", "fold", "joint", "edge", "finish", "grid_clear", "grid_fill", "grid_find", "repel", "repel_apply"];

/// The graphics card's side of cloth: made once, when the first cloth asks for it.
#[derive(Resource)]
pub struct Gpu {
    device: RenderDevice,
    queue: RenderQueue,
    layout: BindGroupLayout,
    pipelines: Vec<ComputePipeline>,
    /// Bytes between the stages in a cloth's stage buffer.
    stage_stride: u64,
}

/// A buffer a step's places are copied into for the CPU to read.
struct Staging {
    buffer: Buffer,
    /// The step it holds, while it's on its way.
    step: Option<u64>,
    ready: Arc<AtomicBool>,
}

/// A cloth on the graphics card.
pub struct GpuCloth {
    particles: u32,
    params: Buffer,
    stages: Buffer,
    state: Buffer,
    joints: Buffer,
    colliders: Buffer,
    group: BindGroup,
    /// Where each colour of edges and folds starts, and how many it has.
    edge_colors: Vec<(u32, u32)>,
    fold_colors: Vec<(u32, u32)>,
    /// Where `topology`'s lists start.
    face_start: u32,
    face_list: u32,
    faces: u32,
    /// The cells in its grid.
    cells: u32,
    /// The small steps the stage buffer is written for.
    iterations: u32,
    staging: Vec<Staging>,
    inv_mass: Vec<f32>,
    /// Steps run.
    pub steps: u64,
}

fn floats(bytes: &mut Vec<u8>, values: &[f32]) {
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
}

fn ranges(ends: &[u32]) -> Vec<(u32, u32)> {
    let mut start = 0;
    ends.iter()
        .map(|&end| {
            let range = (start, end - start);
            start = end;
            range
        })
        .collect()
}

impl Gpu {
    /// Whether a graphics card can run the solver: compute shaders and six storage buffers.
    pub fn supported(device: &RenderDevice) -> bool {
        let limits = device.limits();
        limits.max_storage_buffers_per_shader_stage >= 6 && limits.max_compute_workgroups_per_dimension >= 1024 && limits.max_dynamic_uniform_buffers_per_pipeline_layout >= 1
    }

    pub fn new(device: RenderDevice, queue: RenderQueue) -> Gpu {
        let uniform = |binding: u32, dynamic: bool, size: u64| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: BufferSize::new(size) },
            count: None,
        };
        let storage = |binding: u32, read_only: bool| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(
            "cloth solver",
            &[
                uniform(0, false, PARAMS_SIZE),
                uniform(1, true, STAGE_SIZE),
                storage(2, false),
                storage(3, true),
                storage(4, true),
                storage(5, true),
                storage(6, true),
                uniform(7, false, (MAX_COLLIDERS * COLLIDER_SIZE) as u64),
                storage(8, false),
            ],
        );
        let module = device.create_and_validate_shader_module(ShaderModuleDescriptor { label: Some("cloth solver"), source: ShaderSource::Wgsl(SHADER.into()) });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("cloth solver"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipelines = ENTRY_POINTS
            .iter()
            .map(|entry| {
                device.create_compute_pipeline(&RawComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: PipelineCompilationOptions::default(),
                    cache: None,
                })
            })
            .collect();
        let align = device.limits().min_uniform_buffer_offset_alignment.max(1) as u64;
        let stage_stride = STAGE_SIZE.div_ceil(align) * align;
        Gpu { device, queue, layout, pipelines, stage_stride }
    }

    fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Buffer {
        self.device.create_buffer(&BufferDescriptor { label: Some(label), size: size.max(16), usage, mapped_at_creation: false })
    }

    fn filled(&self, label: &str, bytes: &[u8], usage: BufferUsages) -> Buffer {
        let buffer = self.buffer(label, bytes.len() as u64, usage | BufferUsages::COPY_DST);
        if !bytes.is_empty() {
            self.queue.write_buffer(&buffer, 0, bytes);
        }
        buffer
    }

    /// Puts a cloth on the graphics card, at rest where `places` say (against its origin).
    pub fn add(&self, constraints: &Constraints, model: &ClothModel, places: &[Vec3]) -> GpuCloth {
        let n = model.rest.len();
        // Places (with 1 / mass), places before, velocities, planes, the air's push, and
        // places at rest (with how far inside its colliders each may be).
        let mut state = Vec::with_capacity(n * 16 * 6);
        for (place, weight) in places.iter().zip(&model.inv_mass) {
            floats(&mut state, &[place.x, place.y, place.z, *weight]);
        }
        state.resize(n * 16 * 5, 0);
        for (i, rest) in model.rest.iter().enumerate() {
            floats(&mut state, &[rest.x, rest.y, rest.z, model.slack.get(i).copied().unwrap_or(0.0)]);
        }
        let mut edges = Vec::with_capacity(constraints.edges.len() * 16);
        for edge in &constraints.edges {
            words(&mut edges, &[edge.a, edge.b]);
            floats(&mut edges, &[edge.rest, edge.compliance]);
        }
        let mut folds = Vec::with_capacity(constraints.folds.len() * 32);
        for fold in &constraints.folds {
            words(&mut folds, &fold.v);
            floats(&mut folds, &[fold.angle, fold.compliance, 0.0, 0.0]);
        }
        // Tethers, each particle's first face, the faces at particles, each face's particles.
        let mut topology = Vec::new();
        for tether in &constraints.tethers {
            words(&mut topology, &[tether.anchor, tether.length.to_bits()]);
        }
        let face_start = (topology.len() / 4) as u32;
        words(&mut topology, &constraints.face_start);
        let face_list = (topology.len() / 4) as u32;
        words(&mut topology, &constraints.face_list);
        let faces = (topology.len() / 4) as u32;
        for face in &model.faces {
            words(&mut topology, face);
        }

        let storage = BufferUsages::STORAGE;
        let uniform = BufferUsages::UNIFORM | BufferUsages::COPY_DST;
        let state = self.filled("cloth state", &state, storage | BufferUsages::COPY_SRC);
        let edges = self.filled("cloth edges", &edges, storage);
        let folds = self.filled("cloth folds", &folds, storage);
        let topology = self.filled("cloth topology", &topology, storage);
        let joints = self.buffer("cloth joints", (n * 64) as u64, storage | BufferUsages::COPY_DST);
        let params = self.buffer("cloth params", PARAMS_SIZE, uniform);
        let colliders = self.buffer("cloth colliders", (MAX_COLLIDERS * COLLIDER_SIZE) as u64, uniform);
        // What it keeps off itself by: a first particle for each cell, a next for each
        // particle, and the particles near each one.
        let cells = grid_cells(n);
        let grid = self.buffer("cloth grid", (cells as u64 + n as u64 * (1 + NEAR_MOST as u64)) * 4, storage);
        let edge_colors = ranges(&constraints.edge_colors);
        let fold_colors = ranges(&constraints.fold_colors);
        // Room for the three plain stages, 64 small steps and every colour.
        let stage_count = 3 + 64 + edge_colors.len() + fold_colors.len();
        let stages = self.buffer("cloth stages", stage_count as u64 * self.stage_stride, uniform);
        fn whole(buffer: &Buffer) -> BindingResource<'_> {
            BindingResource::Buffer(BufferBinding { buffer, offset: 0, size: None })
        }
        let group = self.device.create_bind_group(
            "cloth solver",
            &self.layout,
            &[
                BindGroupEntry { binding: 0, resource: whole(&params) },
                BindGroupEntry { binding: 1, resource: BindingResource::Buffer(BufferBinding { buffer: &stages, offset: 0, size: BufferSize::new(STAGE_SIZE) }) },
                BindGroupEntry { binding: 2, resource: whole(&state) },
                BindGroupEntry { binding: 3, resource: whole(&joints) },
                BindGroupEntry { binding: 4, resource: whole(&edges) },
                BindGroupEntry { binding: 5, resource: whole(&folds) },
                BindGroupEntry { binding: 6, resource: whole(&topology) },
                BindGroupEntry { binding: 7, resource: whole(&colliders) },
                BindGroupEntry { binding: 8, resource: whole(&grid) },
            ],
        );
        GpuCloth {
            particles: n as u32,
            params,
            stages,
            state,
            joints,
            colliders,
            group,
            edge_colors,
            fold_colors,
            face_start,
            face_list,
            faces,
            cells,
            iterations: 0,
            staging: Vec::new(),
            inv_mass: model.inv_mass.clone(),
            steps: 0,
        }
    }

    /// Where a stage is in a cloth's stage buffer.
    fn stage(&self, index: usize) -> u32 {
        (index as u64 * self.stage_stride) as u32
    }

    /// Writes a cloth's stages for a number of small steps: three plain ones, one for each
    /// small step (how far through the step it is), then one for each colour.
    fn write_stages(&self, cloth: &mut GpuCloth, iterations: u32) {
        let mut all: Vec<[u32; 4]> = vec![[0, 0, 0, 0], [0, 0, 0, STAGE_FIRST], [0, 0, 0, STAGE_LAST]];
        for iteration in 1..=iterations {
            all.push([0, 0, (iteration as f32 / iterations as f32).to_bits(), 0]);
        }
        for &(start, count) in cloth.edge_colors.iter().chain(&cloth.fold_colors) {
            all.push([start, count, 0, 0]);
        }
        let mut bytes = vec![0u8; all.len() * self.stage_stride as usize];
        for (index, stage) in all.iter().enumerate() {
            let at = index * self.stage_stride as usize;
            for (k, word) in stage.iter().enumerate() {
                bytes[at + k * 4..at + k * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        self.queue.write_buffer(&cloth.stages, 0, &bytes);
        cloth.iterations = iterations;
    }

    /// Runs one step of a cloth and starts reading its places back.
    pub fn run(&self, cloth: &mut GpuCloth, job: &Job) {
        let n = cloth.particles;
        // Small steps beyond 64 have no stage to say how far through the step they are.
        let iterations = job.iterations.clamp(1, 64);
        if cloth.iterations != iterations {
            self.write_stages(cloth, iterations);
        }
        let starts_over = !job.places.is_empty();
        if starts_over {
            // Every particle where its joints put it, at rest.
            let mut bytes = Vec::with_capacity(n as usize * 16);
            for (place, weight) in job.places.iter().zip(&cloth.inv_mass) {
                floats(&mut bytes, &[place.x, place.y, place.z, *weight]);
            }
            self.queue.write_buffer(&cloth.state, 0, &bytes);
            self.queue.write_buffer(&cloth.state, n as u64 * 32, &vec![0u8; n as usize * 16]);
        }
        let moves = !starts_over && (job.all != Affine3A::IDENTITY || job.carry != Vec3::ZERO || job.stop);
        let all = if starts_over { Affine3A::IDENTITY } else { job.all };
        let carry = if starts_over { Vec3::ZERO } else { job.carry };
        let colliders = job.colliders.len().min(MAX_COLLIDERS);
        let (wind, time, drag, lift) = match &job.air {
            Some(air) => (air.wind.clone(), air.time, air.drag, air.lift),
            None => (Default::default(), 0.0, 0.0, 0.0),
        };
        let direction = wind.direction.normalize_or_zero();
        let (x, y, z) = (all.matrix3.row(0), all.matrix3.row(1), all.matrix3.row(2));
        let mut params = Vec::with_capacity(PARAMS_SIZE as usize);
        floats(&mut params, &[x.x, x.y, x.z, all.translation.x, y.x, y.y, y.z, all.translation.y, z.x, z.y, z.z, all.translation.z]);
        floats(&mut params, &[carry.x, carry.y, carry.z, job.dt / iterations as f32]);
        floats(&mut params, &[job.gravity.x, job.gravity.y, job.gravity.z, job.dt]);
        floats(&mut params, &[job.origin.x, job.origin.y, job.origin.z, job.damping]);
        floats(&mut params, &[job.wearer_velocity.x, job.wearer_velocity.y, job.wearer_velocity.z, job.settle]);
        floats(&mut params, &[direction.x, direction.y, direction.z, wind.speed]);
        floats(&mut params, &[wind.gusts, wind.gust_seconds, wind.turbulence, wind.drift]);
        floats(&mut params, &[time, drag, lift, job.friction]);
        floats(&mut params, &[job.thickness, job.max_speed, job.back_stop_radius]);
        words(&mut params, &[job.stop as u32, n, colliders as u32, job.targets.len() as u32, cloth.face_start, cloth.face_list, cloth.faces, cloth.cells, job.self_distance.max(0.0).to_bits()]);
        debug_assert_eq!(params.len() as u64, PARAMS_SIZE);
        self.queue.write_buffer(&cloth.params, 0, &params);

        if !job.targets.is_empty() {
            let mut bytes = Vec::with_capacity(job.targets.len() * 64);
            for target in &job.targets {
                floats(&mut bytes, &target.before.to_array());
                words(&mut bytes, &[target.particle]);
                floats(&mut bytes, &[target.now.x, target.now.y, target.now.z, target.max_distance, target.normal.x, target.normal.y, target.normal.z, target.back_stop, target.drive, 0.0, 0.0, 0.0]);
            }
            self.queue.write_buffer(&cloth.joints, 0, &bytes);
        }
        if colliders > 0 {
            let mut bytes = Vec::with_capacity(colliders * COLLIDER_SIZE);
            for collider in &job.colliders[..colliders] {
                let (kind, size) = match collider.shape {
                    Shape::Sphere { radius } => (0, Vec3::new(radius, 0.0, 0.0)),
                    Shape::Capsule { radius, half_length } => (1, Vec3::new(radius, half_length, 0.0)),
                    Shape::Box { half } => (2, half),
                };
                floats(&mut bytes, &collider.turn.to_array());
                floats(&mut bytes, &collider.place.to_array());
                words(&mut bytes, &[kind]);
                floats(&mut bytes, &[size.x, size.y, size.z, 0.0]);
            }
            self.queue.write_buffer(&cloth.colliders, 0, &bytes);
        }

        let mut encoder = self.device.create_command_encoder(&CommandEncoderDescriptor { label: Some("cloth step") });
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor { label: Some("cloth step"), timestamp_writes: None });
            let mut run = |pipeline: usize, stage: usize, count: u32| {
                if count == 0 {
                    return;
                }
                pass.set_pipeline(&self.pipelines[pipeline]);
                pass.set_bind_group(0, &cloth.group, &[self.stage(stage)]);
                pass.dispatch_workgroups(count.div_ceil(GROUP), 1, 1);
            };
            let plain = STAGE_PLAIN as usize;
            if moves {
                run(BEGIN, plain, n);
            }
            run(AIR, plain, n);
            if job.self_distance > 0.0 {
                run(GRID_CLEAR, plain, cloth.cells);
                run(GRID_FILL, plain, n);
                run(GRID_FIND, plain, n);
            }
            let first_color = 3 + iterations as usize;
            for iteration in 0..iterations {
                run(INTEGRATE, if iteration == 0 { STAGE_FIRST as usize } else { plain }, n);
                for (color, &(_, count)) in cloth.fold_colors.iter().enumerate() {
                    run(FOLD, first_color + cloth.edge_colors.len() + color, count);
                }
                run(JOINT, 3 + iteration as usize, job.targets.len() as u32);
                for (color, &(_, count)) in cloth.edge_colors.iter().enumerate() {
                    run(EDGE, first_color + color, count);
                }
                run(FINISH, if iteration + 1 == iterations { STAGE_LAST as usize } else { plain }, n);
                if job.self_distance > 0.0 {
                    run(REPEL, plain, n);
                    run(REPEL_APPLY, plain, n);
                }
            }
        }
        cloth.steps += 1;

        // The places, on their way back to the CPU in a buffer that's free.
        let bytes = n as u64 * 16;
        let free = match cloth.staging.iter().position(|s| s.step.is_none()) {
            Some(free) => Some(free),
            None if cloth.staging.len() < STAGING => {
                let buffer = self.buffer("cloth places", bytes, BufferUsages::MAP_READ | BufferUsages::COPY_DST);
                cloth.staging.push(Staging { buffer, step: None, ready: Arc::new(AtomicBool::new(false)) });
                Some(cloth.staging.len() - 1)
            }
            None => None,
        };
        if let Some(free) = free {
            encoder.copy_buffer_to_buffer(&cloth.state, 0, &cloth.staging[free].buffer, 0, bytes);
        }
        self.queue.submit([encoder.finish()]);
        if let Some(free) = free {
            let staging = &mut cloth.staging[free];
            staging.step = Some(cloth.steps);
            staging.ready.store(false, Ordering::Release);
            let ready = staging.ready.clone();
            staging.buffer.slice(..bytes).map_async(MapMode::Read, move |result| {
                if result.is_ok() {
                    ready.store(true, Ordering::Release);
                }
            });
        }
    }

    /// The newest step whose places have come back, if one has since the last call: the
    /// step's number, and the places written into `places`. `wait` holds on until every
    /// step run so far has come back (for tests; games never wait).
    pub fn collect(&self, cloth: &mut GpuCloth, places: &mut Vec<Vec3>, wait: bool) -> Option<u64> {
        let _ = self.device.poll(if wait { PollType::wait_indefinitely() } else { PollType::Poll });
        if wait {
            // The graphics card being done isn't yet every read-back being here: those
            // arrive in a poll after it (a few seconds at most, or something is wrong).
            let start = std::time::Instant::now();
            while cloth.staging.iter().any(|s| s.step.is_some() && !s.ready.load(Ordering::Acquire)) && start.elapsed().as_secs() < 5 {
                std::thread::yield_now();
                let _ = self.device.poll(PollType::Poll);
            }
        }
        let newest = cloth.staging.iter().filter(|s| s.step.is_some() && s.ready.load(Ordering::Acquire)).filter_map(|s| s.step).max()?;
        let bytes = cloth.particles as u64 * 16;
        for staging in &mut cloth.staging {
            if staging.step.is_none() || !staging.ready.load(Ordering::Acquire) {
                continue;
            }
            if staging.step == Some(newest)
                && let Ok(view) = staging.buffer.slice(..bytes).get_mapped_range()
            {
                places.clear();
                places.extend(view.chunks_exact(16).map(|p| {
                    let at = |k: usize| f32::from_le_bytes([p[k * 4], p[k * 4 + 1], p[k * 4 + 2], p[k * 4 + 3]]);
                    Vec3::new(at(0), at(1), at(2))
                }));
            }
            staging.buffer.unmap();
            staging.step = None;
            staging.ready.store(false, Ordering::Release);
        }
        Some(newest)
    }
}
