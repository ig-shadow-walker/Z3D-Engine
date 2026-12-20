// z3d's runtime for three.js games: cloth on Jolt's own cloth (a soft body in the game's
// physics world, as in Z3D's engine). It meets the game's physics bodies, which z3d's own
// solver (./solver) doesn't.
//
// A cloth's step: `skin` (where its joints are now), `moveCollider` for each of its shapes,
// `setVelocities` (the air's push), then the physics step itself, then `read`. Places and
// velocities are in the world: x, y, z after each other, one particle after another.

import * as THREE from "three/webgpu";
import type Jolt from "jolt-physics/wasm";
import type { Physics } from "../physics";
import { LAYER_CLOTH, LAYER_CLOTH_COLLIDER, NO_BODY } from "../physics/jolt";
import type { Shape } from "./colliders";
import type { ClothDef } from "./def";
import type { ClothModel } from "./model";

const FLT_MAX = 3.4028234663852886e38;
/** Metres a second no particle goes faster than. */
const MAX_VELOCITY = 500;
/** The radius of the ball behind each particle that `[collide] backstop` keeps it out of. */
const BACK_STOP_RADIUS = 40;

/**
 * Jolt's compliances (along edges, across the weave, bending) for a cloth file.
 *
 * `stretch` and `shear` say how much longer a hanging metre gets under its own weight. Jolt
 * wants a compliance (metres a newton): a metre of cloth weighing `weight` kg/m² pulls its
 * top edge with weight × g newtons a metre of width, so the compliance that lengthens it by
 * `stretch` is stretch / (weight × g).
 */
export function compliances(def: ClothDef, gravity: number): { stretch: number; shear: number; bend: number } {
  const unit = 1 / (def.weight * Math.max(gravity, 1));
  // Bending: 0 is rigid; from there softer by powers of ten up to 1, which has no bending
  // resistance at all (negative: no bend constraints).
  const bend = def.bend <= 0 ? 0 : def.bend >= 0.999 ? -1 : unit * 10 ** (-2.5 + 4 * def.bend);
  return { stretch: def.stretch * unit, shear: (def.shear ?? def.stretch) * unit, bend };
}

/** A cloth as a Jolt soft body, with its colliders as kinematic bodies only cloth meets. */
export class JoltCloth {
  /** Jolt's id of the soft body (its index and sequence number). */
  readonly id: number;
  private readonly body: Jolt.Body;
  private readonly bodyId: Jolt.BodyID;
  private readonly motion: Jolt.SoftBodyMotionProperties;
  private readonly count: number;
  private readonly invMass: Float32Array;
  private readonly joints: Jolt.ArrayMat44;
  private readonly jointCount: number;
  private readonly colliders: Jolt.BodyID[] = [];
  private wearer: number | null = null;
  // A vertex's bytes in Jolt's memory, and where its numbers are in them.
  private readonly stride: number;
  private readonly previousAt: number;
  private readonly positionAt: number;
  private readonly velocityAt: number;
  private readonly place: Jolt.RVec3;
  private readonly turn: Jolt.Quat;
  private readonly zero: Jolt.Vec3;

  /**
   * Adds the cloth to the game's physics world. `invBinds`: what takes rest space into each
   * joint's own (16 numbers each, column by column); `origin`: where the cloth's body
   * starts (its particles are put on their joints by the first `skin`).
   */
  constructor(
    private readonly physics: Physics,
    def: ClothDef,
    model: ClothModel,
    invBinds: Float32Array,
    origin: THREE.Vector3,
  ) {
    const J = physics.Jolt;
    this.count = model.count;
    this.invMass = model.invMass;
    this.jointCount = invBinds.length / 16;

    const shared = new J.SoftBodySharedSettings();
    const vertex = new J.SoftBodySharedSettingsVertex();
    const at = new J.Float3(0, 0, 0);
    for (let i = 0; i < model.count; i++) {
      at.x = model.rest[i * 3];
      at.y = model.rest[i * 3 + 1];
      at.z = model.rest[i * 3 + 2];
      vertex.mPosition = at;
      vertex.mInvMass = model.invMass[i];
      shared.mVertices.push_back(vertex);
    }
    J.destroy(at);
    J.destroy(vertex);
    const face = new J.SoftBodySharedSettingsFace(0, 0, 0, 0);
    for (let t = 0; t < model.faces.length; t += 3) {
      face.set_mVertex(0, model.faces[t]);
      face.set_mVertex(1, model.faces[t + 1]);
      face.set_mVertex(2, model.faces[t + 2]);
      shared.AddFace(face);
    }
    J.destroy(face);

    // Each particle follows its joints. (This build of Jolt can't make these records on
    // their own: the lists are grown and each record filled in where it is.)
    const binds = shared.mInvBindMatrices;
    binds.resize(this.jointCount);
    const matrix = new J.Mat44();
    const column = new J.Vec4(0, 0, 0, 0);
    for (let j = 0; j < this.jointCount; j++) {
      for (let c = 0; c < 4; c++) {
        column.SetX(invBinds[j * 16 + c * 4]);
        column.SetY(invBinds[j * 16 + c * 4 + 1]);
        column.SetZ(invBinds[j * 16 + c * 4 + 2]);
        column.SetW(invBinds[j * 16 + c * 4 + 3]);
        matrix.SetColumn4(c, column);
      }
      const bind = binds.at(j);
      bind.mJointIndex = j;
      bind.mInvBind = matrix;
    }
    J.destroy(column);
    J.destroy(matrix);
    const skinned = shared.mSkinnedConstraints;
    skinned.resize(model.count);
    for (let i = 0; i < model.count; i++) {
      const record = skinned.at(i);
      record.mVertex = i;
      record.mMaxDistance = model.maxDistance[i] < 0 ? FLT_MAX : model.maxDistance[i];
      record.mBackStopDistance = model.backStop.length === 0 || model.backStop[i] < 0 ? FLT_MAX : model.backStop[i];
      record.mBackStopRadius = BACK_STOP_RADIUS;
      // Weights that count, first; they add up to 1 (the model sees to both).
      for (let k = 0; k < 4; k++) {
        const weight = record.get_mWeights(k);
        weight.mInvBindIndex = model.skinJoints[i * 4 + k];
        weight.mWeight = model.skinWeights[i * 4 + k];
      }
    }

    const { stretch, shear, bend } = compliances(def, physics.gravity.length());
    const attributes = new J.SoftBodySharedSettingsVertexAttributes();
    attributes.mCompliance = stretch;
    attributes.mShearCompliance = shear;
    attributes.mBendCompliance = bend < 0 ? FLT_MAX : bend;
    attributes.mLRAType = def.tether === "along" ? J.SoftBodySharedSettings_ELRAType_GeodesicDistance : def.tether === "straight" ? J.SoftBodySharedSettings_ELRAType_EuclideanDistance : J.SoftBodySharedSettings_ELRAType_None;
    attributes.mLRAMaxDistanceMultiplier = 1 + def.stretch;
    const bending = bend < 0 ? J.SoftBodySharedSettings_EBendType_None : def.keep_folds ? J.SoftBodySharedSettings_EBendType_Dihedral : J.SoftBodySharedSettings_EBendType_Distance;
    shared.CreateConstraints(attributes, 1, bending);
    J.destroy(attributes);
    shared.CalculateSkinnedConstraintNormals();
    shared.Optimize();

    this.place = new J.RVec3(origin.x, origin.y, origin.z);
    this.turn = new J.Quat(0, 0, 0, 1);
    this.zero = new J.Vec3(0, 0, 0);
    // Cloth is a member of layer 0 and meets every layer's bodies, or none.
    const layer = physics.world.layer(1, def.collide.world ? 0xffffffff : 0, true, LAYER_CLOTH);
    const settings = new J.SoftBodyCreationSettings(shared, this.place, this.turn, layer);
    settings.mNumIterations = Math.max(def.iterations, 1);
    settings.mLinearDamping = def.damping;
    settings.mMaxLinearVelocity = MAX_VELOCITY;
    settings.mFriction = def.friction;
    settings.mRestitution = 0;
    settings.mGravityFactor = def.gravity;
    settings.mVertexRadius = def.thickness;
    // Cloth hangs from things that move by themselves (bones, a pole): it never sleeps.
    settings.mAllowSleeping = false;
    settings.mFacesDoubleSided = true;
    const body = physics.bodyInterface.CreateSoftBody(settings);
    J.destroy(settings);
    if (J.getPointer(body) === 0) throw new Error("the physics world is full");
    this.body = body;
    this.bodyId = body.GetID();
    physics.bodyInterface.AddBody(this.bodyId, J.EActivation_Activate);
    this.id = this.bodyId.GetIndexAndSequenceNumber() >>> 0;
    this.motion = J.castObject(body.GetMotionProperties(), J.SoftBodyMotionProperties);

    const traits = J.SoftBodyVertexTraits.prototype;
    this.previousAt = traits.mPreviousPositionOffset;
    this.positionAt = traits.mPositionOffset;
    this.velocityAt = traits.mVelocityOffset;
    const vertices = this.motion.GetVertices();
    this.stride = model.count > 1 ? J.getPointer(vertices.at(1)) - J.getPointer(vertices.at(0)) : 0;
    this.joints = new J.ArrayMat44();
    this.joints.resize(this.jointCount);
  }

  // Where the first vertex's numbers start in Jolt's memory.
  private vertices(): number {
    return this.physics.Jolt.getPointer(this.motion.GetVertices().at(0));
  }

  /**
   * Where the cloth's joints are now (16 numbers each, column by column, in the world): its
   * particles follow them through the next step. `hard` puts every particle where its
   * joints say and stops it: for the first step, and after a reset.
   */
  skin(joints: Float32Array, hard: boolean): void {
    const J = this.physics.Jolt;
    if (joints.length < this.jointCount * 16) return;
    // Jolt wants the joints in the body's own space: the world's, from where the body is.
    const root = this.body.GetCenterOfMassTransform();
    const from = root.GetTranslation();
    const x = from.GetX();
    const y = from.GetY();
    const z = from.GetZ();
    const heap = J.HEAPF32;
    const start = J.getPointer(this.joints.data()) >> 2;
    for (let j = 0; j < this.jointCount; j++) {
      const o = start + j * 16;
      for (let k = 0; k < 16; k++) heap[o + k] = joints[j * 16 + k];
      heap[o + 12] = joints[j * 16 + 12] - x;
      heap[o + 13] = joints[j * 16 + 13] - y;
      heap[o + 14] = joints[j * 16 + 14] - z;
    }
    this.motion.SkinVertices(root, this.joints.data(), this.jointCount, hard, this.physics.world.jolt.GetTempAllocator());
  }

  /** Every particle's place and velocity after a step. */
  read(positions: Float32Array, velocities: Float32Array): void {
    const J = this.physics.Jolt;
    const from = this.body.GetCenterOfMassTransform().GetTranslation();
    const x = from.GetX();
    const y = from.GetY();
    const z = from.GetZ();
    const heap = J.HEAPF32;
    const base = this.vertices();
    for (let i = 0; i < this.count; i++) {
      const p = (base + i * this.stride + this.positionAt) >> 2;
      const v = (base + i * this.stride + this.velocityAt) >> 2;
      positions[i * 3] = heap[p] + x;
      positions[i * 3 + 1] = heap[p + 1] + y;
      positions[i * 3 + 2] = heap[p + 2] + z;
      velocities[i * 3] = heap[v];
      velocities[i * 3 + 1] = heap[v + 1];
      velocities[i * 3 + 2] = heap[v + 2];
    }
  }

  private write(positions: Float32Array | null, velocities: Float32Array | null): void {
    const J = this.physics.Jolt;
    const from = this.body.GetCenterOfMassTransform().GetTranslation();
    const x = from.GetX();
    const y = from.GetY();
    const z = from.GetZ();
    const heap = J.HEAPF32;
    const base = this.vertices();
    for (let i = 0; i < this.count; i++) {
      const vertex = base + i * this.stride;
      if (positions) {
        const p = (vertex + this.positionAt) >> 2;
        const before = (vertex + this.previousAt) >> 2;
        heap[p] = heap[before] = positions[i * 3] - x;
        heap[p + 1] = heap[before + 1] = positions[i * 3 + 1] - y;
        heap[p + 2] = heap[before + 2] = positions[i * 3 + 2] - z;
      }
      if (velocities && this.invMass[i] > 0) {
        const v = (vertex + this.velocityAt) >> 2;
        heap[v] = velocities[i * 3];
        heap[v + 1] = velocities[i * 3 + 1];
        heap[v + 2] = velocities[i * 3 + 2];
      }
    }
  }

  /** Stops Jolt simulating the cloth (`true`: it is asleep, far from the camera), or lets it go on. */
  sleep(asleep: boolean): void {
    if (asleep) this.physics.bodyInterface.DeactivateBody(this.bodyId);
    else this.physics.bodyInterface.ActivateBody(this.bodyId);
  }

  /** Puts every particle at a place, at rest: a jump, not a move. */
  setPositions(positions: Float32Array): void {
    this.write(positions, new Float32Array(positions.length));
  }

  /** Puts every particle at a place, keeping its velocity (the cloth is carried along, not thrown). */
  carry(positions: Float32Array): void {
    this.write(positions, null);
  }

  /** Sets every particle's velocity (held particles keep theirs). */
  setVelocities(velocities: Float32Array): void {
    this.write(null, velocities);
  }

  /** Changes a living cloth. `maxDistanceScale` multiplies how far every particle may go from its joints (0 holds the whole cloth on them). */
  set(iterations: number, damping: number, gravity: number, maxDistanceScale: number): void {
    this.motion.SetNumIterations(Math.max(iterations, 1));
    this.motion.SetLinearDamping(damping);
    this.motion.SetGravityFactor(gravity);
    this.motion.SetSkinnedMaxDistanceMultiplier(maxDistanceScale);
  }

  /** Adds a shape only cloth collides with. Returns its number for `moveCollider`. */
  addCollider(shape: Shape, place: THREE.Vector3, turn: THREE.Quaternion, friction: number): number {
    const J = this.physics.Jolt;
    const world = this.physics.world;
    const made = shape.kind === "sphere" ? world.sphere(shape.radius, 1000) : shape.kind === "capsule" ? world.capsule(shape.halfLength, shape.radius, 1000) : world.cuboid(shape.half.x, shape.half.y, shape.half.z, 1000);
    this.place.Set(place.x, place.y, place.z);
    this.turn.Set(turn.x, turn.y, turn.z, turn.w);
    // A kinematic body in a layer only cloth meets.
    const settings = new J.BodyCreationSettings(made, this.place, this.turn, J.EMotionType_Kinematic, world.layer(0, 0, true, LAYER_CLOTH_COLLIDER));
    settings.mFriction = friction;
    settings.mAllowSleeping = false;
    const body = this.physics.bodyInterface.CreateBody(settings);
    J.destroy(settings);
    world.release(made);
    if (J.getPointer(body) === 0) throw new Error("the physics world is full");
    const id = body.GetID();
    this.physics.bodyInterface.AddBody(id, J.EActivation_Activate);
    this.colliders.push(id);
    return this.colliders.length - 1;
  }

  /** Where a collider is by the end of the next step (so the cloth feels how fast it moves); `jumped` puts it there at once. */
  moveCollider(collider: number, place: THREE.Vector3, turn: THREE.Quaternion, jumped: boolean): void {
    const id = this.colliders[collider];
    if (!id) return;
    const bodies = this.physics.bodyInterface;
    this.place.Set(place.x, place.y, place.z);
    this.turn.Set(turn.x, turn.y, turn.z, turn.w);
    if (jumped) {
      bodies.SetPositionAndRotation(id, this.place, this.turn, this.physics.Jolt.EActivation_Activate);
      bodies.SetLinearAndAngularVelocity(id, this.zero, this.zero);
    } else {
      bodies.MoveKinematic(id, this.place, this.turn, this.physics.dt);
    }
  }

  /** The physics body the cloth passes through (the one wearing it), by Jolt's id, or null for none. */
  ignore(body: number | null): void {
    if (body === NO_BODY) body = null;
    if (body === this.wearer) return;
    if (this.wearer !== null) this.physics.world.ignorePair(this.id, this.wearer, false);
    this.wearer = body;
    if (body !== null) this.physics.world.ignorePair(this.id, body, true);
  }

  /** Takes the cloth and its colliders out of the world. */
  remove(): void {
    const J = this.physics.Jolt;
    const bodies = this.physics.bodyInterface;
    this.ignore(null);
    for (const id of [this.bodyId, ...this.colliders]) {
      bodies.RemoveBody(id);
      bodies.DestroyBody(id);
    }
    this.colliders.length = 0;
    J.destroy(this.joints);
    J.destroy(this.place);
    J.destroy(this.turn);
    J.destroy(this.zero);
  }
}
