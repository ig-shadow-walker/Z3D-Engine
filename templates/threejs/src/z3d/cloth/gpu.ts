// z3d's runtime for three.js games: cloth on the graphics card. Runs solver.wgsl (the passes
// of `Solver.run` in ./solver; the file Z3D's engine runs, as it is) as compute shaders, with
// WebGPU on the device three.js draws with. Z3D's engine does the same in its cloth/gpu.rs.
//
// Each cloth has its own buffers. A step writes what changed (the joints' places, the
// colliders, the step's numbers), runs the passes, and copies the particles' places into a
// buffer the page reads a frame or two later: that is what the cloth is drawn from and what
// it reports. Nothing waits for the graphics card.

import type { ClothModel } from "./model";
import { gridCells, NEAR_MOST, POSE, TARGET, type Constraints, type Job } from "./solver";
import shader from "./solver.wgsl?raw";

/** Colliders a cloth on the graphics card can have (the shader's list is this long). */
export const MAX_COLLIDERS = 64;

/** Particles a pass's group works on (the shader's `@workgroup_size`). */
const GROUP = 64;
/** Bytes of the shader's `Params`, `Stage` and `Collider`. */
const PARAMS_SIZE = 208;
const STAGE_SIZE = 16;
const COLLIDER_SIZE = 48;
/** The stage of passes that need none, of a step's first small step, and of its last. */
const STAGE_PLAIN = 0;
const STAGE_FIRST = 1;
const STAGE_LAST = 2;
/** Small steps a step can have (the stages say how far through the step each is). */
const MAX_ITERATIONS = 64;
/** Read-backs that can be on their way at once (a step with all of them busy isn't read). */
const STAGING = 4;
/** No buffer is smaller than this (one of each list's entries fits). */
const LEAST = 64;

// WebGPU's own numbers: what a buffer is for (its `GPUBufferUsage`), the compute stage
// (`GPUShaderStage`) and mapping to read (`GPUMapMode`).
const MAP_READ = 0x0001;
const COPY_SRC = 0x0004;
const COPY_DST = 0x0008;
const UNIFORM = 0x0040;
const STORAGE = 0x0080;
const COMPUTE = 0x4;
const READ = 0x0001;

const BEGIN = 0;
const AIR = 1;
const INTEGRATE = 2;
const FOLD = 3;
const JOINT = 4;
const EDGE = 5;
const FINISH = 6;
const GRID_CLEAR = 7;
const GRID_FILL = 8;
const GRID_FIND = 9;
const REPEL = 10;
const REPEL_APPLY = 11;
const ENTRY_POINTS = ["begin", "air", "integrate", "fold", "joint", "edge", "finish", "grid_clear", "grid_fill", "grid_find", "repel", "repel_apply"];

/** A buffer a step's places are copied into for the page to read. */
interface Staging {
  buffer: GPUBuffer;
  /** The step it holds, while it's on its way (null: it's free). */
  step: number | null;
  ready: boolean;
  /** Done when it has come back (or couldn't). */
  arrived: Promise<void>;
}

/** A cloth on the graphics card. */
export interface GpuCloth {
  particles: number;
  params: GPUBuffer;
  stages: GPUBuffer;
  state: GPUBuffer;
  joints: GPUBuffer;
  colliders: GPUBuffer;
  /** Every buffer of its own, to let go of. */
  buffers: GPUBuffer[];
  group: GPUBindGroup;
  /** Where each colour of edges and folds ends. */
  edgeColors: Uint32Array;
  foldColors: Uint32Array;
  /** Where `topology`'s lists start. */
  faceStart: number;
  faceList: number;
  faces: number;
  /** The cells in its grid. */
  cells: number;
  /** The small steps the stage buffer is written for. */
  iterations: number;
  staging: Staging[];
  invMass: Float32Array;
  /** Places with 1 / mass, to start over from. */
  scratch: Float32Array;
  /** Steps run. */
  steps: number;
  /** The last step isn't being read back: every buffer for that was on its way. */
  owed: boolean;
}

/** The graphics card's side of cloth: made once, when the first cloth asks for it. */
export class Gpu {
  /**
   * Why cloth can't run here after all (the shader didn't compile, the graphics card went
   * away), once that's known: the cloths go back to the CPU.
   */
  failed: string | null = null;
  private readonly layout: GPUBindGroupLayout;
  private readonly pipelines: GPUComputePipeline[];
  /** Bytes between the stages in a cloth's stage buffer. */
  private readonly stageStride: number;
  // Written again every step.
  private readonly params = new ArrayBuffer(PARAMS_SIZE);
  private readonly paramFloats = new Float32Array(this.params);
  private readonly paramWords = new Uint32Array(this.params);
  private readonly shapes = new ArrayBuffer(MAX_COLLIDERS * COLLIDER_SIZE);
  private readonly shapeFloats = new Float32Array(this.shapes);
  private readonly shapeWords = new Uint32Array(this.shapes);
  private readonly offset = new Uint32Array(1);

  /** Whether a graphics card can run the solver: compute shaders and six storage buffers. */
  static supported(device: GPUDevice): boolean {
    const limits = device.limits;
    return limits.maxStorageBuffersPerShaderStage >= 6 && limits.maxComputeWorkgroupsPerDimension >= 1024 && limits.maxDynamicUniformBuffersPerPipelineLayout >= 1;
  }

  constructor(readonly device: GPUDevice) {
    const uniform = (binding: number, dynamic: boolean, size: number): GPUBindGroupLayoutEntry => ({ binding, visibility: COMPUTE, buffer: { type: "uniform", hasDynamicOffset: dynamic, minBindingSize: size } });
    const storage = (binding: number, readOnly: boolean): GPUBindGroupLayoutEntry => ({ binding, visibility: COMPUTE, buffer: { type: readOnly ? "read-only-storage" : "storage" } });
    // What goes wrong making these (a shader this browser doesn't take) is found out later.
    device.pushErrorScope("validation");
    this.layout = device.createBindGroupLayout({
      label: "cloth solver",
      entries: [uniform(0, false, PARAMS_SIZE), uniform(1, true, STAGE_SIZE), storage(2, false), storage(3, true), storage(4, true), storage(5, true), storage(6, true), uniform(7, false, MAX_COLLIDERS * COLLIDER_SIZE), storage(8, false)],
    });
    const module = device.createShaderModule({ label: "cloth solver", code: shader });
    const layout = device.createPipelineLayout({ label: "cloth solver", bindGroupLayouts: [this.layout] });
    this.pipelines = ENTRY_POINTS.map((entryPoint) => device.createComputePipeline({ label: entryPoint, layout, compute: { module, entryPoint } }));
    const fail = (why: string): void => {
      this.failed ??= why;
    };
    void device.popErrorScope().then((error) => {
      if (error) fail(error.message);
    });
    void module.getCompilationInfo().then((info) => {
      const errors = info.messages.filter((message) => message.type === "error").map((message) => `solver.wgsl:${message.lineNum}:${message.linePos}: ${message.message}`);
      if (errors.length > 0) fail(errors.join("; "));
    });
    void device.lost.then((info) => fail(`the graphics card went away (${info.message || info.reason})`));
    const align = Math.max(device.limits.minUniformBufferOffsetAlignment, 1);
    this.stageStride = Math.ceil(STAGE_SIZE / align) * align;
  }

  private buffer(label: string, size: number, usage: number): GPUBuffer {
    return this.device.createBuffer({ label, size: Math.max(Math.ceil(size / 4) * 4, LEAST), usage });
  }

  private filled(label: string, data: Uint32Array | Float32Array, usage: number): GPUBuffer {
    const buffer = this.buffer(label, data.byteLength, usage | COPY_DST);
    if (data.byteLength > 0) this.device.queue.writeBuffer(buffer, 0, data.buffer, data.byteOffset, data.byteLength);
    return buffer;
  }

  /** Puts a cloth on the graphics card, at rest where `places` say (against its origin). */
  add(constraints: Constraints, model: ClothModel, places: Float32Array): GpuCloth {
    const n = model.count;
    // Places (with 1 / mass), places before, velocities, planes, the air's push, and places
    // at rest (with how far inside its colliders each may be).
    const state = new Float32Array(n * 4 * 6);
    for (let i = 0; i < n; i++) {
      state[i * 4] = places[i * 3];
      state[i * 4 + 1] = places[i * 3 + 1];
      state[i * 4 + 2] = places[i * 3 + 2];
      state[i * 4 + 3] = model.invMass[i];
      const rest = (5 * n + i) * 4;
      state[rest] = model.rest[i * 3];
      state[rest + 1] = model.rest[i * 3 + 1];
      state[rest + 2] = model.rest[i * 3 + 2];
      state[rest + 3] = i < model.slack.length ? model.slack[i] : 0;
    }
    // Tethers, each particle's first face, the faces at particles, each face's particles.
    const faceStart = constraints.tetherIndex.length;
    const faceList = faceStart + constraints.faceStart.length;
    const faces = faceList + constraints.faceList.length;
    const topology = new Uint32Array(faces + model.faces.length);
    topology.set(constraints.tetherIndex, 0);
    topology.set(constraints.faceStart, faceStart);
    topology.set(constraints.faceList, faceList);
    topology.set(model.faces, faces);

    const storage = STORAGE;
    const uniform = UNIFORM | COPY_DST;
    const stateBuffer = this.filled("cloth state", state, storage | COPY_SRC);
    const edges = this.filled("cloth edges", constraints.edgeIndex, storage);
    const folds = this.filled("cloth folds", constraints.foldIndex, storage);
    const topologyBuffer = this.filled("cloth topology", topology, storage);
    const joints = this.buffer("cloth joints", n * TARGET * 4, storage | COPY_DST);
    const params = this.buffer("cloth params", PARAMS_SIZE, uniform);
    const colliders = this.buffer("cloth colliders", MAX_COLLIDERS * COLLIDER_SIZE, uniform);
    // What it keeps off itself by: a first particle for each cell, a next for each particle,
    // and the particles near each one.
    const cells = gridCells(n);
    const grid = this.buffer("cloth grid", (cells + n * (1 + NEAR_MOST)) * 4, storage);
    // Room for the three plain stages, 64 small steps and every colour.
    const stageCount = 3 + MAX_ITERATIONS + constraints.edgeColors.length + constraints.foldColors.length;
    const stages = this.buffer("cloth stages", stageCount * this.stageStride, uniform);
    const group = this.device.createBindGroup({
      label: "cloth solver",
      layout: this.layout,
      entries: [
        { binding: 0, resource: { buffer: params } },
        { binding: 1, resource: { buffer: stages, offset: 0, size: STAGE_SIZE } },
        { binding: 2, resource: { buffer: stateBuffer } },
        { binding: 3, resource: { buffer: joints } },
        { binding: 4, resource: { buffer: edges } },
        { binding: 5, resource: { buffer: folds } },
        { binding: 6, resource: { buffer: topologyBuffer } },
        { binding: 7, resource: { buffer: colliders } },
        { binding: 8, resource: { buffer: grid } },
      ],
    });
    return {
      particles: n,
      params,
      stages,
      state: stateBuffer,
      joints,
      colliders,
      buffers: [params, stages, stateBuffer, joints, colliders, edges, folds, topologyBuffer, grid],
      group,
      edgeColors: constraints.edgeColors,
      foldColors: constraints.foldColors,
      faceStart,
      faceList,
      faces,
      cells,
      iterations: 0,
      staging: [],
      invMass: model.invMass,
      scratch: new Float32Array(n * 4),
      steps: 0,
      owed: false,
    };
  }

  /** Takes a cloth off the graphics card. */
  remove(cloth: GpuCloth): void {
    for (const buffer of cloth.buffers) buffer.destroy();
    for (const staging of cloth.staging) staging.buffer.destroy();
    cloth.staging.length = 0;
  }

  /**
   * Writes a cloth's stages for a number of small steps: three plain ones, one for each
   * small step (how far through the step it is), then one for each colour.
   */
  private writeStages(cloth: GpuCloth, iterations: number): void {
    const stride = this.stageStride / 4;
    const count = 3 + iterations + cloth.edgeColors.length + cloth.foldColors.length;
    const words = new Uint32Array(count * stride);
    const floats = new Float32Array(words.buffer);
    words[1 * stride + 3] = STAGE_FIRST;
    words[2 * stride + 3] = STAGE_LAST;
    let at = 3;
    for (let iteration = 1; iteration <= iterations; iteration++) floats[at++ * stride + 2] = iteration / iterations;
    for (const ends of [cloth.edgeColors, cloth.foldColors]) {
      let start = 0;
      for (const end of ends) {
        words[at * stride] = start;
        words[at * stride + 1] = end - start;
        start = end;
        at++;
      }
    }
    this.device.queue.writeBuffer(cloth.stages, 0, words);
    cloth.iterations = iterations;
  }

  /** Runs one step of a cloth and starts reading its places back. */
  run(cloth: GpuCloth, job: Job): void {
    const { device } = this;
    const queue = device.queue;
    const n = cloth.particles;
    // Small steps beyond 64 have no stage to say how far through the step they are.
    const iterations = Math.min(Math.max(Math.floor(job.iterations), 1), MAX_ITERATIONS);
    if (cloth.iterations !== iterations) this.writeStages(cloth, iterations);
    const startsOver = job.places !== null;
    if (job.places) {
      // Every particle where its joints put it, at rest.
      const state = cloth.scratch;
      for (let i = 0; i < n; i++) {
        state[i * 4] = job.places[i * 3];
        state[i * 4 + 1] = job.places[i * 3 + 1];
        state[i * 4 + 2] = job.places[i * 3 + 2];
        state[i * 4 + 3] = cloth.invMass[i];
      }
      queue.writeBuffer(cloth.state, 0, state);
      queue.writeBuffer(cloth.state, n * 32, state.fill(0));
    }
    const carried = job.carry.x !== 0 || job.carry.y !== 0 || job.carry.z !== 0;
    const moves = !startsOver && (job.moves || carried || job.stop);
    const colliders = Math.min(job.shapes.length, MAX_COLLIDERS);
    const air = job.air;

    const floats = this.paramFloats;
    const words = this.paramWords;
    floats.fill(0);
    if (startsOver || !job.moves) {
      floats[0] = floats[5] = floats[10] = 1;
    } else {
      // The rows of what every particle moves by.
      const m = job.all.elements;
      floats.set([m[0], m[4], m[8], m[12], m[1], m[5], m[9], m[13], m[2], m[6], m[10], m[14]], 0);
    }
    if (!startsOver) floats.set([job.carry.x, job.carry.y, job.carry.z], 12);
    floats[15] = job.dt / iterations;
    floats.set([job.gravity.x, job.gravity.y, job.gravity.z, job.dt], 16);
    floats.set([job.origin.x, job.origin.y, job.origin.z, job.damping], 20);
    floats.set([job.wearerVelocity.x, job.wearerVelocity.y, job.wearerVelocity.z, job.settle], 24);
    if (air) {
      const { direction } = air.wind;
      const length = direction.length();
      const scale = length > 0 && Number.isFinite(1 / length) ? 1 / length : 0;
      floats.set([direction.x * scale, direction.y * scale, direction.z * scale, air.wind.speed], 28);
      floats.set([air.wind.gusts, air.wind.gust_seconds, air.wind.turbulence, air.wind.drift], 32);
      floats.set([air.time, air.drag, air.lift], 36);
    }
    floats[39] = job.friction;
    floats.set([job.thickness, job.maxSpeed, job.backStopRadius], 40);
    words.set([job.stop ? 1 : 0, n, colliders, job.targetCount, cloth.faceStart, cloth.faceList, cloth.faces, cloth.cells], 43);
    floats[51] = Math.max(job.selfDistance, 0);
    queue.writeBuffer(cloth.params, 0, this.params);

    if (job.targetCount > 0) queue.writeBuffer(cloth.joints, 0, job.targetIndex.buffer, job.targetIndex.byteOffset, job.targetCount * TARGET * 4);
    if (colliders > 0) {
      const shapeFloats = this.shapeFloats;
      for (let c = 0; c < colliders; c++) {
        const shape = job.shapes[c];
        const pose = c * POSE;
        const at = c * (COLLIDER_SIZE / 4);
        // Its turn, its place and kind, its size.
        shapeFloats.set([job.poses[pose + 3], job.poses[pose + 4], job.poses[pose + 5], job.poses[pose + 6], job.poses[pose], job.poses[pose + 1], job.poses[pose + 2]], at);
        this.shapeWords[at + 7] = shape.kind === "sphere" ? 0 : shape.kind === "capsule" ? 1 : 2;
        if (shape.kind === "sphere") shapeFloats.set([shape.radius, 0, 0, 0], at + 8);
        else if (shape.kind === "capsule") shapeFloats.set([shape.radius, shape.halfLength, 0, 0], at + 8);
        else shapeFloats.set([shape.half.x, shape.half.y, shape.half.z, 0], at + 8);
      }
      queue.writeBuffer(cloth.colliders, 0, this.shapes, 0, colliders * COLLIDER_SIZE);
    }

    const encoder = device.createCommandEncoder({ label: "cloth step" });
    const pass = encoder.beginComputePass({ label: "cloth step" });
    const run = (pipeline: number, stage: number, count: number): void => {
      if (count === 0) return;
      pass.setPipeline(this.pipelines[pipeline]);
      this.offset[0] = stage * this.stageStride;
      pass.setBindGroup(0, cloth.group, this.offset, 0, 1);
      pass.dispatchWorkgroups(Math.ceil(count / GROUP));
    };
    const itself = job.selfDistance > 0;
    if (moves) run(BEGIN, STAGE_PLAIN, n);
    run(AIR, STAGE_PLAIN, n);
    if (itself) {
      run(GRID_CLEAR, STAGE_PLAIN, cloth.cells);
      run(GRID_FILL, STAGE_PLAIN, n);
      run(GRID_FIND, STAGE_PLAIN, n);
    }
    const firstColor = 3 + iterations;
    for (let iteration = 0; iteration < iterations; iteration++) {
      run(INTEGRATE, iteration === 0 ? STAGE_FIRST : STAGE_PLAIN, n);
      for (let color = 0, start = 0; color < cloth.foldColors.length; color++) {
        run(FOLD, firstColor + cloth.edgeColors.length + color, cloth.foldColors[color] - start);
        start = cloth.foldColors[color];
      }
      run(JOINT, 3 + iteration, job.targetCount);
      for (let color = 0, start = 0; color < cloth.edgeColors.length; color++) {
        run(EDGE, firstColor + color, cloth.edgeColors[color] - start);
        start = cloth.edgeColors[color];
      }
      run(FINISH, iteration + 1 === iterations ? STAGE_LAST : STAGE_PLAIN, n);
      if (itself) {
        run(REPEL, STAGE_PLAIN, n);
        run(REPEL_APPLY, STAGE_PLAIN, n);
      }
    }
    pass.end();
    cloth.steps++;

    // The places, on their way back to the page in a buffer that's free.
    const free = this.free(cloth);
    if (free) encoder.copyBufferToBuffer(cloth.state, 0, free.buffer, 0, n * 16);
    queue.submit([encoder.finish()]);
    if (free) this.watch(cloth, free);
    cloth.owed = !free;
  }

  /** A buffer to read a cloth's places back in, if one is free. */
  private free(cloth: GpuCloth): Staging | null {
    let free = cloth.staging.find((staging) => staging.step === null) ?? null;
    if (!free && cloth.staging.length < STAGING) {
      free = { buffer: this.buffer("cloth places", cloth.particles * 16, MAP_READ | COPY_DST), step: null, ready: false, arrived: Promise.resolve() };
      cloth.staging.push(free);
    }
    return free;
  }

  /** Waits for a buffer the cloth's last step is being copied into. */
  private watch(cloth: GpuCloth, staging: Staging): void {
    staging.step = cloth.steps;
    staging.ready = false;
    staging.arrived = staging.buffer.mapAsync(READ, 0, cloth.particles * 16).then(
      () => {
        staging.ready = true;
      },
      () => {
        // It never comes back (the cloth or the graphics card went away meanwhile).
        staging.step = null;
      },
    );
  }

  /**
   * Starts reading back a cloth's last step where `run` couldn't (several steps in one
   * frame had every buffer on its way), once a buffer is free again: a cloth that then
   * stands still is still drawn as its last step left it.
   */
  read(cloth: GpuCloth): void {
    if (!cloth.owed) return;
    const free = this.free(cloth);
    if (!free) return;
    const encoder = this.device.createCommandEncoder({ label: "cloth places" });
    encoder.copyBufferToBuffer(cloth.state, 0, free.buffer, 0, cloth.particles * 16);
    this.device.queue.submit([encoder.finish()]);
    this.watch(cloth, free);
    cloth.owed = false;
  }

  /** Done when every step run so far that is being read back has come back (for checks; games never wait). */
  async arrived(cloth: GpuCloth): Promise<void> {
    await Promise.all(cloth.staging.map((staging) => staging.arrived));
  }

  /**
   * The newest step whose places have come back, if one has since the last call: the step's
   * number, with the places written into `places` (x, y, z after each other, against the
   * step's origin). Null when none has.
   */
  collect(cloth: GpuCloth, places: Float32Array): number | null {
    let newest: number | null = null;
    for (const staging of cloth.staging) if (staging.step !== null && staging.ready && (newest === null || staging.step > newest)) newest = staging.step;
    if (newest === null) return null;
    const bytes = cloth.particles * 16;
    for (const staging of cloth.staging) {
      if (staging.step === null || !staging.ready) continue;
      if (staging.step === newest) {
        const back = new Float32Array(staging.buffer.getMappedRange(0, bytes));
        for (let i = 0; i < cloth.particles; i++) {
          places[i * 3] = back[i * 4];
          places[i * 3 + 1] = back[i * 4 + 1];
          places[i * 3 + 2] = back[i * 4 + 2];
        }
      }
      staging.buffer.unmap();
      staging.step = null;
      staging.ready = false;
    }
    return newest;
  }
}
