// z3d's C interface to Jolt Physics: what z3d's physics components need, and nothing more.
//
// Rust can't call C++ directly, so the Rust side (src/lib.rs) calls these `extern "C"`
// functions. Every function here works on plain numbers, arrays and opaque pointers.

#include <Jolt/Jolt.h>
#include <Jolt/RegisterTypes.h>
#include <Jolt/Core/Factory.h>
#include <Jolt/Core/TempAllocator.h>
#include <Jolt/Core/JobSystemThreadPool.h>
#include <Jolt/Physics/PhysicsSettings.h>
#include <Jolt/Physics/PhysicsSystem.h>
#include <Jolt/Physics/Body/BodyCreationSettings.h>
#include <Jolt/Physics/Body/BodyLock.h>
#include <Jolt/Physics/Collision/Shape/BoxShape.h>
#include <Jolt/Physics/Collision/Shape/SphereShape.h>
#include <Jolt/Physics/Collision/Shape/CapsuleShape.h>
#include <Jolt/Physics/Collision/Shape/CylinderShape.h>
#include <Jolt/Physics/Collision/Shape/ConvexHullShape.h>
#include <Jolt/Physics/Collision/Shape/MeshShape.h>
#include <Jolt/Physics/Collision/Shape/HeightFieldShape.h>
#include <Jolt/Physics/Collision/Shape/ScaledShape.h>
#include <Jolt/Physics/Collision/Shape/StaticCompoundShape.h>
#include <Jolt/Physics/Collision/RayCast.h>
#include <Jolt/Physics/Collision/CastResult.h>
#include <Jolt/Physics/Collision/ShapeCast.h>
#include <Jolt/Physics/Collision/CollideShape.h>
#include <Jolt/Physics/Collision/CollisionCollectorImpl.h>
#include <Jolt/Physics/Collision/NarrowPhaseQuery.h>
#include <Jolt/Physics/Collision/GroupFilter.h>
#include <Jolt/Physics/Constraints/FixedConstraint.h>
#include <Jolt/Physics/Constraints/HingeConstraint.h>
#include <Jolt/Physics/Constraints/SliderConstraint.h>
#include <Jolt/Physics/Constraints/PointConstraint.h>
#include <Jolt/Physics/Constraints/DistanceConstraint.h>
#include <Jolt/Physics/Character/CharacterVirtual.h>
#include <Jolt/Physics/Body/BodyFilter.h>
#include <Jolt/Physics/SoftBody/SoftBodySharedSettings.h>
#include <Jolt/Physics/SoftBody/SoftBodyCreationSettings.h>
#include <Jolt/Physics/SoftBody/SoftBodyMotionProperties.h>

#include <algorithm>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <map>
#include <mutex>
#include <set>
#include <thread>
#include <tuple>
#include <vector>

JPH_SUPPRESS_WARNINGS

using namespace JPH;

namespace {

// ---------------------------------------------------------------------------------------
// Layers. z3d's collision layers are two 32-bit masks per collider (member of, collides
// with). Jolt gives each body one 16-bit object layer, so each distinct (masks, moving)
// combination gets an object layer, kept in a table the filters read.
//
// Cloth has kinds of its own. A cloth (a soft body) meets bodies as its masks say, but
// queries and characters never meet it. A cloth collider (a shape following a bone) meets
// cloth and nothing else.

constexpr uint8 KIND_BODY = 0;
constexpr uint8 KIND_CLOTH = 1;
constexpr uint8 KIND_CLOTH_COLLIDER = 2;

struct LayerInfo {
	uint32 member;
	uint32 collides;
	bool moving;
	uint8 kind;
};

constexpr BroadPhaseLayer BP_STATIC(0);
constexpr BroadPhaseLayer BP_MOVING(1);

class Layers final : public BroadPhaseLayerInterface, public ObjectVsBroadPhaseLayerFilter, public ObjectLayerPairFilter {
public:
	Layers() { table.reserve(1 << 16); }

	// Only changed between steps, on the thread that steps.
	ObjectLayer Get(uint32 member, uint32 collides, bool moving, uint8 kind = KIND_BODY) {
		for (size_t i = 0; i < table.size(); ++i) {
			const LayerInfo &info = table[i];
			if (info.member == member && info.collides == collides && info.moving == moving && info.kind == kind)
				return ObjectLayer(i);
		}
		if (table.size() >= 0xFFFF)
			return 0;
		table.push_back({ member, collides, moving, kind });
		return ObjectLayer(table.size() - 1);
	}

	const LayerInfo &Info(ObjectLayer layer) const { return table[layer]; }

	uint GetNumBroadPhaseLayers() const override { return 2; }
	BroadPhaseLayer GetBroadPhaseLayer(ObjectLayer layer) const override { return table[layer].moving ? BP_MOVING : BP_STATIC; }
#if defined(JPH_EXTERNAL_PROFILE) || defined(JPH_PROFILE_ENABLED)
	const char *GetBroadPhaseLayerName(BroadPhaseLayer layer) const override { return layer == BP_MOVING ? "moving" : "static"; }
#endif

	// Object against broad phase layer: things that don't move never meet each other.
	bool ShouldCollide(ObjectLayer layer, BroadPhaseLayer bp) const override { return table[layer].moving || bp == BP_MOVING; }

	// Object against object: each one's member mask meets the other's collides-with mask.
	// Cloth colliders meet cloth only, whatever the masks; cloth doesn't meet cloth.
	bool ShouldCollide(ObjectLayer a, ObjectLayer b) const override {
		const LayerInfo &x = table[a];
		const LayerInfo &y = table[b];
		if (x.kind == KIND_CLOTH_COLLIDER || y.kind == KIND_CLOTH_COLLIDER)
			return x.kind == KIND_CLOTH || y.kind == KIND_CLOTH;
		if (x.kind == KIND_CLOTH && y.kind == KIND_CLOTH)
			return false;
		return (x.moving || y.moving) && (x.member & y.collides) != 0 && (y.member & x.collides) != 0;
	}

private:
	std::vector<LayerInfo> table;
};

// ---------------------------------------------------------------------------------------
// Contacts, reported per collider: a body made of several colliders is a compound shape, and
// a collider is its sub-shape index.

uint32 SubShapeIndex(const Shape *shape, const SubShapeID &id) {
	if (shape->GetType() == EShapeType::Compound) {
		SubShapeID remainder;
		return static_cast<const CompoundShape *>(shape)->GetSubShapeIndexFromID(id, remainder);
	}
	return 0;
}

struct ContactEvent {
	uint32 body1, sub1, body2, sub2;
	uint8 added;
};

// Jolt reports contacts as removed when a body falls asleep, and added again when it wakes.
// For z3d a resting ball still touches the floor, so a sleeping body's contacts are kept
// ("asleep") and only reported ended once the bodies are awake and Jolt didn't find them again.
class Contacts final : public ContactListener {
public:
	PhysicsSystem *system = nullptr;

	void OnContactAdded(const Body &body1, const Body &body2, const ContactManifold &manifold, ContactSettings &) override {
		uint32 sub1 = SubShapeIndex(body1.GetShape(), manifold.mSubShapeID1);
		uint32 sub2 = SubShapeIndex(body2.GetShape(), manifold.mSubShapeID2);
		std::lock_guard<std::mutex> lock(mutex);
		Key key { body1.GetID().GetIndexAndSequenceNumber(), manifold.mSubShapeID1.GetValue(), body2.GetID().GetIndexAndSequenceNumber(), manifold.mSubShapeID2.GetValue() };
		auto found = known.find(key);
		if (found != known.end()) {
			// Woke up still touching.
			found->second.asleep = false;
			found->second.unconfirmed = 0;
			return;
		}
		known[key] = { sub1, sub2, false, 0 };
		events.push_back({ std::get<0>(key), sub1, std::get<2>(key), sub2, 1 });
	}

	void OnContactRemoved(const SubShapeIDPair &pair) override {
		bool asleep = Sleeping(pair.GetBody1ID()) || Sleeping(pair.GetBody2ID());
		std::lock_guard<std::mutex> lock(mutex);
		Key key { pair.GetBody1ID().GetIndexAndSequenceNumber(), pair.GetSubShapeID1().GetValue(), pair.GetBody2ID().GetIndexAndSequenceNumber(), pair.GetSubShapeID2().GetValue() };
		auto found = known.find(key);
		if (found == known.end())
			return;
		if (asleep) {
			found->second.asleep = true;
			found->second.unconfirmed = 0;
			return;
		}
		Ended(found);
	}

	// After a step: contacts kept for sleeping bodies whose bodies are awake again but that
	// Jolt hasn't found again for two steps have ended.
	void Sweep() {
		std::lock_guard<std::mutex> lock(mutex);
		for (auto it = known.begin(); it != known.end();) {
			auto next = std::next(it);
			if (it->second.asleep) {
				BodyID a(std::get<0>(it->first)), b(std::get<2>(it->first));
				bool gone = !Exists(a) || !Exists(b);
				bool awake = Awake(a) || Awake(b);
				if (gone || (awake && ++it->second.unconfirmed >= 2))
					Ended(it);
			}
			it = next;
		}
	}

	uint32 Drain(ContactEvent *out, uint32 capacity) {
		std::lock_guard<std::mutex> lock(mutex);
		// The order threads reported them in varies; sorted, the same steps give the same list.
		if (drained == 0)
			std::stable_sort(events.begin(), events.end(), [](const ContactEvent &a, const ContactEvent &b) {
				return std::tie(a.body1, a.sub1, a.body2, a.sub2, a.added) < std::tie(b.body1, b.sub1, b.body2, b.sub2, b.added);
			});
		uint32 n = 0;
		while (drained < events.size() && n < capacity)
			out[n++] = events[drained++];
		if (drained == events.size()) {
			events.clear();
			drained = 0;
		}
		return n;
	}

private:
	using Key = std::tuple<uint32, uint32, uint32, uint32>;
	struct Known {
		uint32 sub1, sub2;
		bool asleep;
		uint32 unconfirmed;
	};

	void Ended(std::map<Key, Known>::iterator found) {
		events.push_back({ std::get<0>(found->first), found->second.sub1, std::get<2>(found->first), found->second.sub2, 0 });
		known.erase(found);
	}

	bool Exists(BodyID id) const { return system->GetBodyInterfaceNoLock().IsAdded(id); }
	// A moving body that's asleep (static bodies are never active, nor asleep).
	bool Sleeping(BodyID id) const {
		const BodyInterface &bodies = system->GetBodyInterfaceNoLock();
		return bodies.IsAdded(id) && bodies.GetMotionType(id) != EMotionType::Static && !bodies.IsActive(id);
	}
	bool Awake(BodyID id) const { return system->GetBodyInterfaceNoLock().IsActive(id); }

	std::mutex mutex;
	std::map<Key, Known> known;
	std::vector<ContactEvent> events;
	size_t drained = 0;
};

// Two touching bodies use the average of their friction (z3d's rule on every engine);
// restitution keeps Jolt's default, the larger of the two (also z3d's rule).
float AverageFriction(const Body &a, const SubShapeID &, const Body &b, const SubShapeID &) {
	return 0.5f * (a.GetFriction() + b.GetFriction());
}

void TraceToStderr(const char *format, ...) {
	va_list args;
	va_start(args, format);
	std::fprintf(stderr, "Jolt: ");
	std::vfprintf(stderr, format, args);
	std::fprintf(stderr, "\n");
	va_end(args);
}

#ifdef JPH_ENABLE_ASSERTS
bool AssertToStderr(const char *expression, const char *message, const char *file, uint line) {
	std::fprintf(stderr, "Jolt assertion %s:%u: (%s) %s\n", file, line, expression, message != nullptr ? message : "");
	return false;
}
#endif

std::once_flag started;

void Start() {
	std::call_once(started, [] {
		RegisterDefaultAllocator();
		JPH::Trace = TraceToStderr;
		JPH_IF_ENABLE_ASSERTS(JPH::AssertFailed = AssertToStderr;)
		Factory::sInstance = new Factory();
		RegisterTypes();
	});
}

void SetError(const char *message, char *error, uint32 error_len) {
	if (error != nullptr && error_len > 0) {
		std::strncpy(error, message, error_len - 1);
		error[error_len - 1] = 0;
	}
}

Vec3 V(const float *v) { return Vec3(v[0], v[1], v[2]); }
Quat Q(const float *q) { return Quat(q[0], q[1], q[2], q[3]).Normalized(); }
void Out(Vec3 v, float *out) { out[0] = v.GetX(); out[1] = v.GetY(); out[2] = v.GetZ(); }

} // namespace

// -------------------------------------------------------------------------------------------
// The C interface.

// Pairs of bodies that don't collide with each other (joined bodies, by default). A body in
// such a pair gets a collision group whose id is its body index.
class IgnoredPairs final : public GroupFilter {
public:
	std::set<std::pair<uint32, uint32>> pairs;

	static std::pair<uint32, uint32> Key(uint32 a, uint32 b) { return a < b ? std::make_pair(a, b) : std::make_pair(b, a); }

	bool CanCollide(const CollisionGroup &a, const CollisionGroup &b) const override {
		if (pairs.empty() || a.GetGroupID() == CollisionGroup::cInvalidGroup || b.GetGroupID() == CollisionGroup::cInvalidGroup)
			return true;
		return pairs.count(Key(a.GetGroupID(), b.GetGroupID())) == 0;
	}

	// Forgets the pairs of a body that's gone, as its index can be reused.
	void Forget(uint32 index) {
		for (auto it = pairs.begin(); it != pairs.end();)
			it = (it->first == index || it->second == index) ? pairs.erase(it) : std::next(it);
	}
};

struct ZjWorld {
	Layers layers;
	Contacts contacts;
	TempAllocatorImpl temp { 32 * 1024 * 1024 };
	JobSystemThreadPool jobs;
	PhysicsSystem system;
	Ref<IgnoredPairs> ignored = new IgnoredPairs();

	explicit ZjWorld(uint32 threads) : jobs(cMaxPhysicsJobs, cMaxPhysicsBarriers, int(threads)) {}
};

// A joint's settings, in world space: the points on each body, and each body's axis (the
// hinge's or slider's) and a direction across it.
struct ZjJointSettings {
	float point1[3];
	float point2[3];
	float axis1[3];
	float normal1[3];
	float axis2[3];
	float normal2[3];
	// Radians for hinges, length units for sliders and distances.
	float limit_min;
	float limit_max;
	float motor_target;
	float max_force;
	// 0 fixed, 1 hinge, 2 slider, 3 ball (point), 4 distance.
	uint8 kind;
	uint8 has_limits;
	// 0 none, 1 speed, 2 position.
	uint8 motor;
	uint8 collide;
};

struct ZjJoint {
	Ref<TwoBodyConstraint> constraint;
	uint32 body1;
	uint32 body2;
	bool ignoring;
};

struct ZjShape {
	RefConst<Shape> shape;
};

struct ZjBodySettings {
	float position[3];
	float rotation[4];
	float linear_velocity[3];
	float angular_velocity[3];
	uint32 member;
	uint32 collides;
	float friction;
	float restitution;
	float gravity_scale;
	float linear_damping;
	float angular_damping;
	// Mass in kg in place of the one the shapes' sizes and densities give; 0 for none.
	float mass;
	// 0 static, 1 kinematic, 2 dynamic.
	uint8 motion;
	uint8 sensor;
	uint8 ccd;
	// Jolt's EAllowedDOFs bits.
	uint8 allowed_dofs;
};

struct ZjQueryFilter {
	uint32 layers;
	uint8 include_sensors;
	const uint32 *exclude;
	uint32 exclude_len;
};

struct ZjHit {
	uint32 body;
	uint32 sub;
	float distance;
	float point[3];
	float normal[3];
};

namespace {

ZjShape *Wrap(const Shape *shape) {
	ZjShape *wrapped = new ZjShape;
	wrapped->shape = shape;
	return wrapped;
}

ZjShape *Make(const ShapeSettings &settings, char *error, uint32 error_len) {
	ShapeSettings::ShapeResult result = settings.Create();
	if (result.HasError()) {
		SetError(result.GetError().c_str(), error, error_len);
		return nullptr;
	}
	return Wrap(result.Get());
}

// What a query may hit: the layers asked for, without excluded bodies (and sensors, unless
// asked).
class QueryLayers final : public ObjectLayerFilter {
public:
	QueryLayers(const Layers &layers, uint32 mask) : layers(layers), mask(mask) {}
	bool ShouldCollide(ObjectLayer layer) const override {
		const LayerInfo &info = layers.Info(layer);
		return info.kind == KIND_BODY && (info.member & mask) != 0;
	}

private:
	const Layers &layers;
	uint32 mask;
};

// What a character meets: the bodies its layer collides with, never cloth.
class CharacterLayers final : public ObjectLayerFilter {
public:
	CharacterLayers(const Layers &layers, ObjectLayer mine) : layers(layers), mine(mine) {}
	bool ShouldCollide(ObjectLayer layer) const override { return layers.Info(layer).kind == KIND_BODY && layers.ShouldCollide(mine, layer); }

private:
	const Layers &layers;
	ObjectLayer mine;
};

class QueryBodies final : public BodyFilter {
public:
	explicit QueryBodies(const ZjQueryFilter &filter) : filter(filter) {}
	bool ShouldCollide(const BodyID &id) const override {
		for (uint32 i = 0; i < filter.exclude_len; ++i)
			if (filter.exclude[i] == id.GetIndexAndSequenceNumber())
				return false;
		return true;
	}
	bool ShouldCollideLocked(const Body &body) const override { return filter.include_sensors != 0 || !body.IsSensor(); }

private:
	const ZjQueryFilter &filter;
};

void Normal(ZjWorld *world, BodyID body, const SubShapeID &sub, RVec3 point, float *out) {
	BodyLockRead lock(world->system.GetBodyLockInterface(), body);
	if (lock.Succeeded())
		Out(lock.GetBody().GetWorldSpaceSurfaceNormal(sub, point), out);
	else
		Out(Vec3::sZero(), out);
}

uint32 SubOf(ZjWorld *world, BodyID body, const SubShapeID &sub) {
	BodyLockRead lock(world->system.GetBodyLockInterface(), body);
	return lock.Succeeded() ? SubShapeIndex(lock.GetBody().GetShape(), sub) : 0;
}

} // namespace

extern "C" {

// --- Shapes. Each returns a new shape (release it with zj_shape_release) or null, with the
// reason in `error`.

ZjShape *zj_shape_sphere(float radius, float density) {
	Start();
	SphereShapeSettings settings(radius);
	settings.mDensity = density;
	return Make(settings, nullptr, 0);
}

ZjShape *zj_shape_box(float hx, float hy, float hz, float density) {
	Start();
	float convex_radius = std::min({ cDefaultConvexRadius, hx, hy, hz });
	BoxShapeSettings settings(Vec3(hx, hy, hz), convex_radius);
	settings.mDensity = density;
	return Make(settings, nullptr, 0);
}

ZjShape *zj_shape_capsule(float half_length, float radius, float density) {
	Start();
	CapsuleShapeSettings settings(half_length, radius);
	settings.mDensity = density;
	return Make(settings, nullptr, 0);
}

ZjShape *zj_shape_cylinder(float half_height, float radius, float density) {
	Start();
	float convex_radius = std::min({ cDefaultConvexRadius, half_height, radius });
	CylinderShapeSettings settings(half_height, radius, convex_radius);
	settings.mDensity = density;
	return Make(settings, nullptr, 0);
}

ZjShape *zj_shape_convex_hull(const float *points, uint32 count, float density, char *error, uint32 error_len) {
	Start();
	Array<Vec3> list;
	list.reserve(count);
	for (uint32 i = 0; i < count; ++i)
		list.push_back(V(points + 3 * i));
	ConvexHullShapeSettings settings(list);
	settings.mDensity = density;
	return Make(settings, error, error_len);
}

ZjShape *zj_shape_mesh(const float *vertices, uint32 vertex_count, const uint32 *triangles, uint32 triangle_count, char *error, uint32 error_len) {
	Start();
	VertexList list;
	list.reserve(vertex_count);
	for (uint32 i = 0; i < vertex_count; ++i)
		list.push_back(Float3(vertices[3 * i], vertices[3 * i + 1], vertices[3 * i + 2]));
	IndexedTriangleList tris;
	tris.reserve(triangle_count);
	for (uint32 i = 0; i < triangle_count; ++i)
		tris.push_back(IndexedTriangle(triangles[3 * i], triangles[3 * i + 1], triangles[3 * i + 2]));
	MeshShapeSettings settings(list, tris);
	return Make(settings, error, error_len);
}

// Ground from a grid of heights: `columns` samples along X by `rows` along Z, row after row,
// `sx` and `sz` apart, heights times `sy`, the grid centred in X and Z. `holes` (null for none)
// has a byte per sample; a hole takes away every triangle it's a corner of, which is what
// Jolt's "no collision" height does. Jolt splits each square along the diagonal from sample
// (x, y) to (x + 1, y + 1), as z3d does. Jolt's grid is square and at least 4 samples a side,
// so a grid that isn't is padded with holes on its +X or +Z side; nothing is resampled (Jolt
// pads it again to a whole number of its blocks by itself).
ZjShape *zj_shape_heightfield(const float *heights, const uint8 *holes, uint32 columns, uint32 rows, float sx, float sy, float sz, char *error, uint32 error_len) {
	Start();
	uint32 n = std::max({ columns, rows, 4u });
	HeightFieldShapeSettings settings;
	settings.mSampleCount = n;
	settings.mOffset = Vec3(-0.5f * float(columns - 1) * sx, 0.0f, -0.5f * float(rows - 1) * sz);
	settings.mScale = Vec3(sx, sy, sz);
	// Jolt stores heights as steps of a 65535th of the height range, then packs each block of
	// samples into fewer bits; 16 bits keeps every step (8, Jolt's default, can be off by a
	// 255th of a block's range).
	settings.mBitsPerSample = 16;
	settings.mHeightSamples.resize(size_t(n) * n, HeightFieldShapeConstants::cNoCollisionValue);
	for (uint32 row = 0; row < rows; ++row)
		for (uint32 column = 0; column < columns; ++column) {
			size_t i = size_t(row) * columns + column;
			if (holes == nullptr || holes[i] == 0)
				settings.mHeightSamples[size_t(row) * n + column] = heights[i];
		}
	return Make(settings, error, error_len);
}

ZjShape *zj_shape_scaled(const ZjShape *shape, float sx, float sy, float sz) {
	return Wrap(new ScaledShape(shape->shape, Vec3(sx, sy, sz)));
}

// A shape made of several: `positions` (3 each) and `rotations` (x, y, z, w each) place each
// part. The parts' order is their sub-shape index in contacts and hits.
ZjShape *zj_shape_compound(const ZjShape *const *shapes, const float *positions, const float *rotations, uint32 count, char *error, uint32 error_len) {
	StaticCompoundShapeSettings settings;
	for (uint32 i = 0; i < count; ++i)
		settings.AddShape(V(positions + 3 * i), Q(rotations + 4 * i), shapes[i]->shape.GetPtr());
	return Make(settings, error, error_len);
}

void zj_shape_release(ZjShape *shape) { delete shape; }

// --- Worlds.

ZjWorld *zj_world_create(uint32 max_bodies, uint32 threads) {
	Start();
	ZjWorld *world = new ZjWorld(threads);
	world->system.Init(max_bodies, 0, max_bodies, 10240 + max_bodies / 4, world->layers, world->layers, world->layers);
	world->contacts.system = &world->system;
	world->system.SetContactListener(&world->contacts);
	world->system.SetCombineFriction(AverageFriction);
	return world;
}

void zj_world_destroy(ZjWorld *world) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyIDVector ids;
	world->system.GetBodies(ids);
	for (BodyID id : ids) {
		bodies.RemoveBody(id);
		bodies.DestroyBody(id);
	}
	delete world;
}

void zj_world_set_gravity(ZjWorld *world, float x, float y, float z) { world->system.SetGravity(Vec3(x, y, z)); }

void zj_world_optimize(ZjWorld *world) { world->system.OptimizeBroadPhase(); }

// One step of `dt` seconds. Returns Jolt's error flags (0 when all went well).
uint32 zj_world_step(ZjWorld *world, float dt) {
	uint32 problems = uint32(world->system.Update(dt, 1, &world->temp, &world->jobs));
	world->contacts.Sweep();
	return problems;
}

// Contacts that started (`added` 1) or ended (0) since the last call, up to `capacity`.
uint32 zj_world_contact_events(ZjWorld *world, ContactEvent *out, uint32 capacity) {
	return world->contacts.Drain(out, capacity);
}

// --- Bodies. Ids are Jolt's (index and sequence number); 0xFFFFFFFF means none.

uint32 zj_body_add(ZjWorld *world, const ZjShape *shape, const ZjBodySettings *s) {
	EMotionType motion = s->motion == 2 ? EMotionType::Dynamic : s->motion == 1 ? EMotionType::Kinematic : EMotionType::Static;
	bool moving = motion != EMotionType::Static;
	BodyCreationSettings settings(shape->shape, RVec3(V(s->position)), Q(s->rotation), motion, world->layers.Get(s->member, s->collides, moving));
	settings.mIsSensor = s->sensor != 0;
	settings.mMotionQuality = s->ccd != 0 ? EMotionQuality::LinearCast : EMotionQuality::Discrete;
	settings.mAllowedDOFs = EAllowedDOFs(s->allowed_dofs);
	settings.mFriction = s->friction;
	settings.mRestitution = s->restitution;
	settings.mGravityFactor = s->gravity_scale;
	settings.mLinearDamping = s->linear_damping;
	settings.mAngularDamping = s->angular_damping;
	settings.mLinearVelocity = V(s->linear_velocity);
	settings.mAngularVelocity = V(s->angular_velocity);
	if (s->mass > 0.0f) {
		settings.mOverrideMassProperties = EOverrideMassProperties::CalculateInertia;
		settings.mMassPropertiesOverride.mMass = s->mass;
	}
	// Kinematic bodies can sense static ones, like dynamic bodies can.
	settings.mCollideKinematicVsNonDynamic = s->sensor != 0;
	BodyID id = world->system.GetBodyInterface().CreateAndAddBody(settings, moving ? EActivation::Activate : EActivation::DontActivate);
	return id.IsInvalid() ? 0xFFFFFFFF : id.GetIndexAndSequenceNumber();
}

void zj_body_remove(ZjWorld *world, uint32 id) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyID body(id);
	world->ignored->Forget(body.GetIndex());
	bodies.RemoveBody(body);
	bodies.DestroyBody(body);
}

void zj_body_set_transform(ZjWorld *world, uint32 id, const float *position, const float *rotation) {
	world->system.GetBodyInterface().SetPositionAndRotation(BodyID(id), RVec3(V(position)), Q(rotation), EActivation::Activate);
}

void zj_body_set_velocity(ZjWorld *world, uint32 id, const float *linear, const float *angular) {
	world->system.GetBodyInterface().SetLinearAndAngularVelocity(BodyID(id), V(linear), V(angular));
}

void zj_body_add_force(ZjWorld *world, uint32 id, const float *force, const float *torque) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	bodies.AddForceAndTorque(BodyID(id), V(force), V(torque), EActivation::Activate);
}

// `point` (world space) may be null: the centre of mass.
void zj_body_add_impulse(ZjWorld *world, uint32 id, const float *impulse, const float *point, const float *angular) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyID body(id);
	if (point != nullptr)
		bodies.AddImpulse(body, V(impulse), RVec3(V(point)));
	else
		bodies.AddImpulse(body, V(impulse));
	bodies.AddAngularImpulse(body, V(angular));
}

void zj_body_state(ZjWorld *world, uint32 id, float *position, float *rotation, float *linear, float *angular) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyID body(id);
	RVec3 p;
	Quat q;
	bodies.GetPositionAndRotation(body, p, q);
	Out(Vec3(p), position);
	rotation[0] = q.GetX();
	rotation[1] = q.GetY();
	rotation[2] = q.GetZ();
	rotation[3] = q.GetW();
	Out(bodies.GetLinearVelocity(body), linear);
	Out(bodies.GetAngularVelocity(body), angular);
}

// --- Questions. `direction` has the ray's (or cast's) length.

bool zj_cast_ray(ZjWorld *world, const float *origin, const float *direction, const ZjQueryFilter *filter, ZjHit *hit) {
	RRayCast ray { RVec3(V(origin)), V(direction) };
	RayCastResult result;
	QueryLayers layers(world->layers, filter->layers);
	QueryBodies bodies(*filter);
	if (!world->system.GetNarrowPhaseQuery().CastRay(ray, result, {}, layers, bodies))
		return false;
	RVec3 point = ray.GetPointOnRay(result.mFraction);
	hit->body = result.mBodyID.GetIndexAndSequenceNumber();
	hit->sub = SubOf(world, result.mBodyID, result.mSubShapeID2);
	hit->distance = result.mFraction * ray.mDirection.Length();
	Out(Vec3(point), hit->point);
	Normal(world, result.mBodyID, result.mSubShapeID2, point, hit->normal);
	return true;
}

// Every hit, up to `capacity`, nearest first. Returns how many there are in all.
uint32 zj_cast_ray_all(ZjWorld *world, const float *origin, const float *direction, const ZjQueryFilter *filter, ZjHit *out, uint32 capacity) {
	RRayCast ray { RVec3(V(origin)), V(direction) };
	RayCastSettings settings;
	AllHitCollisionCollector<CastRayCollector> collector;
	QueryLayers layers(world->layers, filter->layers);
	QueryBodies bodies(*filter);
	world->system.GetNarrowPhaseQuery().CastRay(ray, settings, collector, {}, layers, bodies);
	collector.Sort();
	uint32 n = 0;
	for (const RayCastResult &result : collector.mHits) {
		if (n < capacity) {
			RVec3 point = ray.GetPointOnRay(result.mFraction);
			ZjHit &hit = out[n];
			hit.body = result.mBodyID.GetIndexAndSequenceNumber();
			hit.sub = SubOf(world, result.mBodyID, result.mSubShapeID2);
			hit.distance = result.mFraction * ray.mDirection.Length();
			Out(Vec3(point), hit.point);
			Normal(world, result.mBodyID, result.mSubShapeID2, point, hit.normal);
		}
		++n;
	}
	return n;
}

bool zj_cast_shape(ZjWorld *world, const ZjShape *shape, const float *position, const float *rotation, const float *direction, const ZjQueryFilter *filter, ZjHit *hit) {
	RShapeCast cast = RShapeCast::sFromWorldTransform(shape->shape, Vec3::sOne(), RMat44::sRotationTranslation(Q(rotation), RVec3(V(position))), V(direction));
	ShapeCastSettings settings;
	ClosestHitCollisionCollector<CastShapeCollector> collector;
	QueryLayers layers(world->layers, filter->layers);
	QueryBodies bodies(*filter);
	world->system.GetNarrowPhaseQuery().CastShape(cast, settings, RVec3::sZero(), collector, {}, layers, bodies);
	if (!collector.HadHit())
		return false;
	const ShapeCastResult &result = collector.mHit;
	hit->body = result.mBodyID2.GetIndexAndSequenceNumber();
	hit->sub = SubOf(world, result.mBodyID2, result.mSubShapeID2);
	hit->distance = result.mFraction * cast.mDirection.Length();
	Out(result.mContactPointOn2, hit->point);
	Vec3 axis = result.mPenetrationAxis;
	Out(axis.IsNearZero() ? Vec3::sZero() : -axis.Normalized(), hit->normal);
	return true;
}

// The colliders overlapping a shape, up to `capacity`. Returns how many there are in all.
uint32 zj_overlaps(ZjWorld *world, const ZjShape *shape, const float *position, const float *rotation, const ZjQueryFilter *filter, ZjHit *out, uint32 capacity) {
	RMat44 transform = RMat44::sRotationTranslation(Q(rotation), RVec3(V(position))).PreTranslated(shape->shape->GetCenterOfMass());
	CollideShapeSettings settings;
	AllHitCollisionCollector<CollideShapeCollector> collector;
	QueryLayers layers(world->layers, filter->layers);
	QueryBodies bodies(*filter);
	world->system.GetNarrowPhaseQuery().CollideShape(shape->shape, Vec3::sOne(), transform, settings, RVec3::sZero(), collector, {}, layers, bodies);
	uint32 n = 0;
	for (const CollideShapeResult &result : collector.mHits) {
		if (n < capacity) {
			out[n].body = result.mBodyID2.GetIndexAndSequenceNumber();
			out[n].sub = SubOf(world, result.mBodyID2, result.mSubShapeID2);
			out[n].distance = 0.0f;
			Out(result.mContactPointOn2, out[n].point);
			Out(Vec3::sZero(), out[n].normal);
		}
		++n;
	}
	return n;
}

// --- Joints. `body1` may be 0xFFFFFFFF: the world. Returns null if a body isn't there.

static void SetIgnored(ZjWorld *world, uint32 body1, uint32 body2, bool ignore) {
	if (body1 == 0xFFFFFFFF || body2 == 0xFFFFFFFF)
		return;
	BodyID a(body1), b(body2);
	auto key = IgnoredPairs::Key(a.GetIndex(), b.GetIndex());
	if (!ignore) {
		world->ignored->pairs.erase(key);
		return;
	}
	world->ignored->pairs.insert(key);
	BodyInterface &bodies = world->system.GetBodyInterface();
	for (BodyID id : { a, b })
		bodies.SetCollisionGroup(id, CollisionGroup(world->ignored, id.GetIndex(), 0));
}

ZjJoint *zj_joint_add(ZjWorld *world, uint32 body1, uint32 body2, const ZjJointSettings *s) {
	TwoBodyConstraintSettings *settings = nullptr;
	FixedConstraintSettings fixed;
	HingeConstraintSettings hinge;
	SliderConstraintSettings slider;
	PointConstraintSettings point;
	DistanceConstraintSettings distance;
	MotorSettings motor(5.0f, 1.0f);
	motor.SetForceLimit(s->max_force);
	motor.SetTorqueLimit(s->max_force);
	switch (s->kind) {
	case 1:
		hinge.mPoint1 = RVec3(V(s->point1));
		hinge.mPoint2 = RVec3(V(s->point2));
		hinge.mHingeAxis1 = V(s->axis1);
		hinge.mNormalAxis1 = V(s->normal1);
		hinge.mHingeAxis2 = V(s->axis2);
		hinge.mNormalAxis2 = V(s->normal2);
		if (s->has_limits) {
			// Jolt's hinge limits include the starting angle (0).
			hinge.mLimitsMin = std::clamp(s->limit_min, -JPH_PI, 0.0f);
			hinge.mLimitsMax = std::clamp(s->limit_max, 0.0f, JPH_PI);
		}
		hinge.mMotorSettings = motor;
		settings = &hinge;
		break;
	case 2:
		slider.mPoint1 = RVec3(V(s->point1));
		slider.mPoint2 = RVec3(V(s->point2));
		slider.mSliderAxis1 = V(s->axis1);
		slider.mNormalAxis1 = V(s->normal1);
		slider.mSliderAxis2 = V(s->axis2);
		slider.mNormalAxis2 = V(s->normal2);
		if (s->has_limits) {
			slider.mLimitsMin = std::min(s->limit_min, 0.0f);
			slider.mLimitsMax = std::max(s->limit_max, 0.0f);
		}
		slider.mMotorSettings = motor;
		settings = &slider;
		break;
	case 3:
		point.mPoint1 = RVec3(V(s->point1));
		point.mPoint2 = RVec3(V(s->point2));
		settings = &point;
		break;
	case 4:
		distance.mPoint1 = RVec3(V(s->point1));
		distance.mPoint2 = RVec3(V(s->point2));
		distance.mMinDistance = s->limit_min;
		distance.mMaxDistance = s->limit_max;
		settings = &distance;
		break;
	default:
		fixed.mPoint1 = RVec3(V(s->point1));
		fixed.mPoint2 = RVec3(V(s->point2));
		fixed.mAxisX1 = V(s->normal1);
		fixed.mAxisY1 = V(s->axis1);
		fixed.mAxisX2 = V(s->normal2);
		fixed.mAxisY2 = V(s->axis2);
		settings = &fixed;
		break;
	}
	// A motor pushing against limits: more solver passes, so the limits hold.
	if (s->has_limits && s->motor != 0) {
		settings->mNumVelocityStepsOverride = 30;
		settings->mNumPositionStepsOverride = 10;
	}
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyID id1 = body1 == 0xFFFFFFFF ? BodyID() : BodyID(body1);
	TwoBodyConstraint *made = bodies.CreateConstraint(settings, id1, BodyID(body2));
	if (made == nullptr)
		return nullptr;
	ZjJoint *joint = new ZjJoint { made, body1, body2, s->collide == 0 };
	world->system.AddConstraint(made);
	if (s->motor != 0) {
		EMotorState state = s->motor == 1 ? EMotorState::Velocity : EMotorState::Position;
		if (s->kind == 1) {
			HingeConstraint *h = static_cast<HingeConstraint *>(made);
			h->SetMotorState(state);
			if (s->motor == 1)
				h->SetTargetAngularVelocity(s->motor_target);
			else
				h->SetTargetAngle(s->motor_target);
		} else if (s->kind == 2) {
			SliderConstraint *sl = static_cast<SliderConstraint *>(made);
			sl->SetMotorState(state);
			if (s->motor == 1)
				sl->SetTargetVelocity(s->motor_target);
			else
				sl->SetTargetPosition(s->motor_target);
		}
	}
	if (joint->ignoring)
		SetIgnored(world, body1, body2, true);
	bodies.ActivateConstraint(made);
	return joint;
}

void zj_joint_remove(ZjWorld *world, ZjJoint *joint) {
	// Bodies a joint held still may be asleep: wake them, so they move on their own again.
	world->system.GetBodyInterface().ActivateConstraint(joint->constraint);
	world->system.RemoveConstraint(joint->constraint);
	if (joint->ignoring)
		SetIgnored(world, joint->body1, joint->body2, false);
	delete joint;
}

// --- Cloth: Jolt's soft bodies. A cloth is a body of its own in the world: stepping the world
// moves it, and it collides with the bodies its masks say (pushing the dynamic ones) and with
// cloth colliders. Its vertices follow joints as far as each one's `max_distance` lets it.

struct ZjClothSettings {
	// 3 per vertex: the rest pose, in the cloth's own space.
	const float *positions;
	// 1 per vertex: 0 holds a vertex where its joints put it.
	const float *inv_masses;
	// 3 per face.
	const uint32 *faces;
	// 16 per joint (column by column): takes a rest position into the joint's space.
	const float *inv_binds;
	// 4 per vertex: the joints that move it, and how much each (0 ends the list).
	const uint32 *skin_joints;
	const float *skin_weights;
	// 1 per vertex: how far it may go from where its joints put it; negative for anywhere.
	const float *max_distances;
	// 1 per vertex, or null: how far behind its skinned place it may go; negative for anywhere.
	const float *back_stops;
	uint32 vertex_count;
	uint32 face_count;
	uint32 joint_count;
	float position[3];
	float rotation[4];
	uint32 member;
	uint32 collides;
	uint32 iterations;
	// Jolt's compliances (the inverse of stiffness; 0 is rigid): along edges, across quads, and
	// for bending (negative for no bend constraints).
	float compliance;
	float shear_compliance;
	float bend_compliance;
	float lra_multiplier;
	float back_stop_radius;
	float linear_damping;
	float max_velocity;
	float friction;
	float restitution;
	float gravity_scale;
	float vertex_radius;
	// 0 none, 1 distance, 2 dihedral.
	uint8 bend;
	// Long range attachments: 0 none, 1 straight-line distance, 2 distance along the cloth.
	uint8 lra;
};

static SoftBodyMotionProperties *ClothOf(Body &body) {
	return body.IsSoftBody() ? static_cast<SoftBodyMotionProperties *>(body.GetMotionProperties()) : nullptr;
}

uint32 zj_cloth_add(ZjWorld *world, const ZjClothSettings *s, char *error, uint32 error_len) {
	Start();
	if (s->vertex_count == 0 || s->face_count == 0) {
		SetError("a cloth needs vertices and faces", error, error_len);
		return 0xFFFFFFFF;
	}
	Ref<SoftBodySharedSettings> shared = new SoftBodySharedSettings();
	shared->mVertices.reserve(s->vertex_count);
	for (uint32 i = 0; i < s->vertex_count; ++i) {
		SoftBodySharedSettings::Vertex vertex;
		vertex.mPosition = Float3(s->positions[3 * i], s->positions[3 * i + 1], s->positions[3 * i + 2]);
		vertex.mInvMass = s->inv_masses[i];
		shared->mVertices.push_back(vertex);
	}
	shared->mFaces.reserve(s->face_count);
	for (uint32 i = 0; i < s->face_count; ++i) {
		SoftBodySharedSettings::Face face(s->faces[3 * i], s->faces[3 * i + 1], s->faces[3 * i + 2]);
		if (face.mVertex[0] >= s->vertex_count || face.mVertex[1] >= s->vertex_count || face.mVertex[2] >= s->vertex_count) {
			SetError("a cloth face names a vertex past the last one", error, error_len);
			return 0xFFFFFFFF;
		}
		if (!face.IsDegenerate())
			shared->AddFace(face);
	}
	if (s->joint_count > 0) {
		shared->mInvBindMatrices.reserve(s->joint_count);
		for (uint32 j = 0; j < s->joint_count; ++j)
			shared->mInvBindMatrices.push_back(SoftBodySharedSettings::InvBind(j, Mat44::sLoadFloat4x4(reinterpret_cast<const Float4 *>(s->inv_binds + 16 * j))));
		shared->mSkinnedConstraints.reserve(s->vertex_count);
		for (uint32 i = 0; i < s->vertex_count; ++i) {
			float max_distance = s->max_distances[i] < 0.0f ? FLT_MAX : s->max_distances[i];
			float back_stop = s->back_stops == nullptr || s->back_stops[i] < 0.0f ? FLT_MAX : s->back_stops[i];
			SoftBodySharedSettings::Skinned skinned(i, max_distance, back_stop, s->back_stop_radius);
			uint32 used = 0;
			for (uint32 w = 0; w < 4; ++w) {
				float weight = s->skin_weights[4 * i + w];
				uint32 joint = s->skin_joints[4 * i + w];
				if (weight <= 0.0f || joint >= s->joint_count)
					continue;
				skinned.mWeights[used++] = SoftBodySharedSettings::SkinWeight(joint, weight);
			}
			// A vertex no joint moves has nothing to follow.
			if (used == 0)
				continue;
			skinned.NormalizeWeights();
			shared->mSkinnedConstraints.push_back(skinned);
		}
	}
	SoftBodySharedSettings::VertexAttributes attributes;
	attributes.mCompliance = s->compliance;
	attributes.mShearCompliance = s->shear_compliance;
	attributes.mBendCompliance = s->bend_compliance < 0.0f ? FLT_MAX : s->bend_compliance;
	attributes.mLRAType = s->lra == 2 ? SoftBodySharedSettings::ELRAType::GeodesicDistance
		: s->lra == 1 ? SoftBodySharedSettings::ELRAType::EuclideanDistance : SoftBodySharedSettings::ELRAType::None;
	attributes.mLRAMaxDistanceMultiplier = s->lra_multiplier;
	SoftBodySharedSettings::EBendType bend = s->bend_compliance < 0.0f || s->bend == 0 ? SoftBodySharedSettings::EBendType::None
		: s->bend == 2 ? SoftBodySharedSettings::EBendType::Dihedral : SoftBodySharedSettings::EBendType::Distance;
	shared->CreateConstraints(&attributes, 1, bend);
	shared->CalculateSkinnedConstraintNormals();
	shared->Optimize();

	SoftBodyCreationSettings settings(shared, RVec3(V(s->position)), Q(s->rotation), world->layers.Get(s->member, s->collides, true, KIND_CLOTH));
	settings.mNumIterations = std::max(s->iterations, 1u);
	settings.mLinearDamping = s->linear_damping;
	settings.mMaxLinearVelocity = s->max_velocity;
	settings.mFriction = s->friction;
	settings.mRestitution = s->restitution;
	settings.mGravityFactor = s->gravity_scale;
	settings.mVertexRadius = s->vertex_radius;
	// Cloth hangs from things that move by themselves (bones, a pole): it never sleeps on
	// its own; z3d stops stepping what's far away.
	settings.mAllowSleeping = false;
	settings.mFacesDoubleSided = true;
	BodyID id = world->system.GetBodyInterface().CreateAndAddSoftBody(settings, EActivation::Activate);
	if (id.IsInvalid()) {
		SetError("the physics world is full", error, error_len);
		return 0xFFFFFFFF;
	}
	return id.GetIndexAndSequenceNumber();
}

uint32 zj_cloth_vertex_count(ZjWorld *world, uint32 id) {
	BodyLockWrite lock(world->system.GetBodyLockInterface(), BodyID(id));
	SoftBodyMotionProperties *cloth = lock.Succeeded() ? ClothOf(lock.GetBody()) : nullptr;
	return cloth != nullptr ? uint32(cloth->GetVertices().size()) : 0;
}

// Where the joints are now (16 numbers each, column by column, in world space): vertices
// follow them through the next step. `hard` puts every vertex where its joints say and stops
// it: for the first step, and after the cloth's owner jumped somewhere else.
void zj_cloth_skin(ZjWorld *world, uint32 id, const float *joints, uint32 joint_count, uint8 hard) {
	BodyLockWrite lock(world->system.GetBodyLockInterface(), BodyID(id));
	SoftBodyMotionProperties *cloth = lock.Succeeded() ? ClothOf(lock.GetBody()) : nullptr;
	if (cloth == nullptr || cloth->GetSettings()->mInvBindMatrices.size() > joint_count)
		return;
	RMat44 com = lock.GetBody().GetCenterOfMassTransform();
	Mat44 to_cloth = com.Inversed().ToMat44();
	std::vector<Mat44> local(joint_count);
	for (uint32 j = 0; j < joint_count; ++j)
		local[j] = to_cloth * Mat44::sLoadFloat4x4(reinterpret_cast<const Float4 *>(joints + 16 * j));
	cloth->SkinVertices(com, local.data(), joint_count, hard != 0, world->temp);
}

// Every vertex's place and velocity, in world space (3 numbers each). Returns how many.
uint32 zj_cloth_read(ZjWorld *world, uint32 id, float *positions, float *velocities, uint32 capacity) {
	BodyLockWrite lock(world->system.GetBodyLockInterface(), BodyID(id));
	SoftBodyMotionProperties *cloth = lock.Succeeded() ? ClothOf(lock.GetBody()) : nullptr;
	if (cloth == nullptr)
		return 0;
	RMat44 com = lock.GetBody().GetCenterOfMassTransform();
	const Array<SoftBodyVertex> &vertices = cloth->GetVertices();
	uint32 n = std::min(uint32(vertices.size()), capacity);
	for (uint32 i = 0; i < n; ++i) {
		if (positions != nullptr)
			Out(Vec3(com * vertices[i].mPosition), positions + 3 * i);
		if (velocities != nullptr)
			Out(com.Multiply3x3(vertices[i].mVelocity), velocities + 3 * i);
	}
	return n;
}

// Sets every vertex's velocity (wind and other pushes are added this way), and its place too
// when `positions` is given (which also forgets where it was: a jump, not a move).
void zj_cloth_write(ZjWorld *world, uint32 id, const float *positions, const float *velocities, uint32 count) {
	BodyLockWrite lock(world->system.GetBodyLockInterface(), BodyID(id));
	SoftBodyMotionProperties *cloth = lock.Succeeded() ? ClothOf(lock.GetBody()) : nullptr;
	if (cloth == nullptr)
		return;
	RMat44 com = lock.GetBody().GetCenterOfMassTransform();
	RMat44 to_cloth = com.Inversed();
	Array<SoftBodyVertex> &vertices = cloth->GetVertices();
	uint32 n = std::min(uint32(vertices.size()), count);
	for (uint32 i = 0; i < n; ++i) {
		if (positions != nullptr) {
			vertices[i].mPosition = Vec3(to_cloth * RVec3(V(positions + 3 * i)));
			vertices[i].mPreviousPosition = vertices[i].mPosition;
		}
		if (velocities != nullptr && vertices[i].mInvMass > 0.0f)
			vertices[i].mVelocity = com.Multiply3x3Transposed(V(velocities + 3 * i));
	}
}

// Settings that can change while the cloth lives. `max_distance_scale` multiplies every
// vertex's max distance (0 holds the whole cloth on its joints).
void zj_cloth_set(ZjWorld *world, uint32 id, uint32 iterations, float linear_damping, float gravity_scale, float max_distance_scale) {
	BodyLockWrite lock(world->system.GetBodyLockInterface(), BodyID(id));
	SoftBodyMotionProperties *cloth = lock.Succeeded() ? ClothOf(lock.GetBody()) : nullptr;
	if (cloth == nullptr)
		return;
	cloth->SetNumIterations(std::max(iterations, 1u));
	cloth->SetLinearDamping(linear_damping);
	cloth->SetGravityFactor(gravity_scale);
	cloth->SetSkinnedMaxDistanceMultiplier(max_distance_scale);
}

// Stops stepping a cloth (it is too far away to be worth simulating), or starts again.
void zj_cloth_sleep(ZjWorld *world, uint32 id, uint8 asleep) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	if (asleep != 0)
		bodies.DeactivateBody(BodyID(id));
	else
		bodies.ActivateBody(BodyID(id));
}

// Moves the whole cloth along (its owner jumped): every vertex keeps its place in the cloth.
void zj_cloth_shift(ZjWorld *world, uint32 id, const float *by) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	BodyID body(id);
	bodies.SetPosition(body, bodies.GetPosition(body) + RVec3(V(by)), EActivation::Activate);
}

// A shape only cloth collides with (a capsule along an arm): a kinematic body.
uint32 zj_cloth_collider_add(ZjWorld *world, const ZjShape *shape, const float *position, const float *rotation, float friction) {
	BodyCreationSettings settings(shape->shape, RVec3(V(position)), Q(rotation), EMotionType::Kinematic, world->layers.Get(0, 0, true, KIND_CLOTH_COLLIDER));
	settings.mFriction = friction;
	settings.mAllowSleeping = false;
	BodyID id = world->system.GetBodyInterface().CreateAndAddBody(settings, EActivation::Activate);
	return id.IsInvalid() ? 0xFFFFFFFF : id.GetIndexAndSequenceNumber();
}

// Where a cloth collider is by the end of the next step of `dt` seconds (so the cloth feels
// how fast it moves); `dt` 0 puts it there at once.
void zj_cloth_collider_move(ZjWorld *world, uint32 id, const float *position, const float *rotation, float dt) {
	BodyInterface &bodies = world->system.GetBodyInterface();
	if (dt > 0.0f) {
		bodies.MoveKinematic(BodyID(id), RVec3(V(position)), Q(rotation), dt);
	} else {
		bodies.SetPositionAndRotation(BodyID(id), RVec3(V(position)), Q(rotation), EActivation::Activate);
		bodies.SetLinearAndAngularVelocity(BodyID(id), Vec3::sZero(), Vec3::sZero());
	}
}

// Whether two bodies leave each other alone (a cape and the capsule of the one wearing it).
void zj_ignore_pair(ZjWorld *world, uint32 body1, uint32 body2, uint8 ignore) { SetIgnored(world, body1, body2, ignore != 0); }

// --- Characters: Jolt's CharacterVirtual, with an inner body so queries and other bodies
// see it. Update characters between steps, one at a time.

struct ZjCharacterSettings {
	float position[3];
	float rotation[4];
	float up[3];
	// Radians.
	float max_slope;
	float step_height;
	float snap_down;
	// The most force it pushes bodies with (N); 0 for not at all.
	float max_strength;
	float mass;
	uint32 member;
	uint32 collides;
};

struct ZjCharacterState {
	float position[3];
	float velocity[3];
	float ground_normal[3];
	uint32 ground_body;
	// 0 on the ground, 1 on ground too steep, 2 touching something that doesn't hold it, 3 in the air.
	uint8 ground_state;
};

struct ZjCharacter {
	Ref<CharacterVirtual> character;
	ObjectLayer layer;
	Vec3 up;
	float step_height;
	float snap_down;
};

ZjCharacter *zj_character_add(ZjWorld *world, const ZjShape *shape, const ZjCharacterSettings *s, uint32 *inner_body) {
	ObjectLayer layer = world->layers.Get(s->member, s->collides, true);
	Ref<CharacterVirtualSettings> settings = new CharacterVirtualSettings();
	settings->mShape = shape->shape;
	settings->mUp = V(s->up);
	settings->mMaxSlopeAngle = s->max_slope;
	settings->mMaxStrength = s->max_strength;
	settings->mMass = s->mass;
	settings->mInnerBodyShape = shape->shape;
	settings->mInnerBodyLayer = layer;
	ZjCharacter *made = new ZjCharacter {
		new CharacterVirtual(settings, RVec3(V(s->position)), Q(s->rotation), 0, &world->system),
		layer, V(s->up), s->step_height, s->snap_down,
	};
	*inner_body = made->character->GetInnerBodyID().GetIndexAndSequenceNumber();
	return made;
}

void zj_character_remove(ZjWorld *world, ZjCharacter *character) {
	world->ignored->Forget(character->character->GetInnerBodyID().GetIndex());
	delete character;
}

void zj_character_set_position(ZjWorld *, ZjCharacter *character, const float *position) {
	character->character->SetPosition(RVec3(V(position)));
}

void zj_character_update(ZjWorld *world, ZjCharacter *c, float dt, const float *velocity, const float *gravity, ZjCharacterState *out) {
	CharacterVirtual &character = *c->character;
	character.SetLinearVelocity(V(velocity));
	CharacterVirtual::ExtendedUpdateSettings update;
	update.mStickToFloorStepDown = -c->up * c->snap_down;
	update.mWalkStairsStepUp = c->up * c->step_height;
	IgnoreSingleBodyFilter itself(character.GetInnerBodyID());
	CharacterLayers meets(world->layers, c->layer);
	character.ExtendedUpdate(dt, V(gravity), update, world->system.GetDefaultBroadPhaseLayerFilter(c->layer), meets, itself, {}, world->temp);
	RVec3 position = character.GetPosition();
	Vec3 moved = character.GetLinearVelocity();
	Vec3 normal = character.GetGroundNormal();
	for (int i = 0; i < 3; ++i) {
		out->position[i] = float(position[i]);
		out->velocity[i] = moved[i];
		out->ground_normal[i] = normal[i];
	}
	out->ground_state = uint8(character.GetGroundState());
	BodyID ground = character.GetGroundBodyID();
	out->ground_body = ground.IsInvalid() ? 0xFFFFFFFF : ground.GetIndexAndSequenceNumber();
}

} // extern "C"
