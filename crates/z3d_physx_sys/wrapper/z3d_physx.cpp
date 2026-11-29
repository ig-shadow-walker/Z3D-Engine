// z3d's C interface to NVIDIA PhysX: the same interface as z3d's Jolt one
// (crates/z3d_jolt_sys/wrapper/z3d_jolt.cpp), so one backend in z3d_physics serves both.
//
// Rust can't call C++ directly, so the Rust side (src/lib.rs) calls these `extern "C"`
// functions. Positions and directions are 3 floats, rotations 4 (x, y, z, w). Bodies are
// ids this interface gives them; 0xFFFFFFFF means none.
//
// PhysX runs on the CPU here. Where PhysX differs from what z3d expects, this file makes up
// the difference: capsules lie along X in PhysX (z3d's stand along Y), there's no gravity scale
// per body (z3d applies the scaled gravity itself), kinematic bodies move only to targets
// (z3d turns their velocity into one each step), and its character controller doesn't keep to
// the ground or push bodies by itself.

#include <PxPhysicsAPI.h>
#if Z3D_PHYSX_GPU
#include <gpu/PxGpu.h>
#include <cudamanager/PxCudaContextManager.h>
#endif
#include <cooking/PxCooking.h>
#include <characterkinematic/PxControllerManager.h>
#include <characterkinematic/PxCapsuleController.h>
#include <characterkinematic/PxBoxController.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <mutex>
#include <string>
#include <tuple>
#include <unordered_map>
#include <vector>

using namespace physx;

namespace {

const uint32_t kNone = 0xFFFFFFFF;

// --- PhysX itself, once for the whole program.

class Errors final : public PxErrorCallback {
public:
	// While z3d finds out whether a graphics card can run physics, PhysX's complaints (no
	// NVIDIA card, no GPU library) aren't errors: the game runs on the CPU.
	bool quiet = false;
	void reportError(PxErrorCode::Enum code, const char *message, const char *file, int line) override {
		if (quiet || code == PxErrorCode::eDEBUG_INFO || code == PxErrorCode::eDEBUG_WARNING)
			return;
		std::fprintf(stderr, "PhysX: %s (%s:%d)\n", message, file, line);
	}
};

PxDefaultAllocator gAllocator;
Errors gErrors;
PxFoundation *gFoundation = nullptr;
PxPhysics *gPhysics = nullptr;
std::once_flag gStarted;

void Start() {
	std::call_once(gStarted, [] {
		gFoundation = PxCreateFoundation(PX_PHYSICS_VERSION, gAllocator, gErrors);
		gPhysics = PxCreatePhysics(PX_PHYSICS_VERSION, *gFoundation, PxTolerancesScale(), false, nullptr);
		PxInitExtensions(*gPhysics, nullptr);
	});
}

// --- Physics on an NVIDIA graphics card (Windows PCs; see build.rs). PhysX loads NVIDIA's GPU
// library when asked for a CUDA context; with no library or no NVIDIA card there is none, and
// worlds run on the CPU.

#if Z3D_PHYSX_GPU
// Where the GPU library is, when it isn't next to the program (z3d says, in Z3D_PHYSX_GPU_DLL).
class GpuLibrary final : public PxGpuLoadHook {
public:
	std::string path;
	const char *getPhysXGpuDllName() const override { return path.c_str(); }
};

GpuLibrary gGpuLibrary;
PxCudaContextManager *gCuda = nullptr;
std::once_flag gCudaTried;

// The graphics card's CUDA context, or null when physics can't run on one here.
PxCudaContextManager *Cuda() {
	std::call_once(gCudaTried, [] {
		const char *path = std::getenv("Z3D_PHYSX_GPU_DLL");
		if (path != nullptr && path[0] != 0) {
			gGpuLibrary.path = path;
			PxSetPhysXGpuLoadHook(&gGpuLibrary);
		}
		gErrors.quiet = true;
		PxCudaContextManagerDesc desc;
		PxCudaContextManager *cuda = PxCreateCudaContextManager(*gFoundation, desc, nullptr);
		if (cuda != nullptr && !cuda->contextIsValid()) {
			cuda->release();
			cuda = nullptr;
		}
		gErrors.quiet = false;
		gCuda = cuda;
	});
	return gCuda;
}
#endif

PxVec3 V(const float *v) { return PxVec3(v[0], v[1], v[2]); }
PxQuat Q(const float *q) { return PxQuat(q[0], q[1], q[2], q[3]).getNormalized(); }
void Out(const PxVec3 &v, float *out) {
	out[0] = v.x;
	out[1] = v.y;
	out[2] = v.z;
}

void SetError(const char *message, char *error, uint32_t error_len) {
	if (error != nullptr && error_len > 0) {
		std::strncpy(error, message, error_len - 1);
		error[error_len - 1] = 0;
	}
}

// PhysX's capsules lie along X; z3d's stand along Y.
const PxQuat kUpright(PxHalfPi, PxVec3(0, 0, 1));

// --- Collision filtering: z3d's layers (word0 member, word1 collides with), and word2 bit 0
// for continuous collision detection.

PxFilterFlags Filter(PxFilterObjectAttributes a0, PxFilterData d0, PxFilterObjectAttributes a1, PxFilterData d1, PxPairFlags &flags, const void *, PxU32) {
	if ((d0.word0 & d1.word1) == 0 || (d1.word0 & d0.word1) == 0)
		return PxFilterFlag::eKILL;
	if (PxFilterObjectIsTrigger(a0) || PxFilterObjectIsTrigger(a1)) {
		flags = PxPairFlag::eTRIGGER_DEFAULT;
		return PxFilterFlag::eDEFAULT;
	}
	// Static and kinematic bodies don't touch each other (sensors still sense them).
	bool moving0 = PxGetFilterObjectType(a0) == PxFilterObjectType::eRIGID_DYNAMIC && !PxFilterObjectIsKinematic(a0);
	bool moving1 = PxGetFilterObjectType(a1) == PxFilterObjectType::eRIGID_DYNAMIC && !PxFilterObjectIsKinematic(a1);
	if (!moving0 && !moving1)
		return PxFilterFlag::eKILL;
	flags = PxPairFlag::eCONTACT_DEFAULT | PxPairFlag::eNOTIFY_TOUCH_FOUND | PxPairFlag::eNOTIFY_TOUCH_LOST;
	if (((d0.word2 | d1.word2) & 1) != 0)
		flags |= PxPairFlag::eDETECT_CCD_CONTACT;
	return PxFilterFlag::eDEFAULT;
}

} // namespace

// --- The structures shared with Rust (the same as the Jolt interface's).

struct ContactEvent {
	uint32_t body1;
	uint32_t sub1;
	uint32_t body2;
	uint32_t sub2;
	uint8_t added;
};

struct ZpQueryFilter {
	uint32_t layers;
	uint8_t include_sensors;
	const uint32_t *exclude;
	uint32_t exclude_len;
};

struct ZpHit {
	uint32_t body;
	uint32_t sub;
	float distance;
	float point[3];
	float normal[3];
};

struct ZpBodySettings {
	float position[3];
	float rotation[4];
	float linear_velocity[3];
	float angular_velocity[3];
	uint32_t member;
	uint32_t collides;
	float friction;
	float restitution;
	float gravity_scale;
	float linear_damping;
	float angular_damping;
	float mass;
	uint8_t motion;
	uint8_t sensor;
	uint8_t ccd;
	uint8_t allowed_dofs;
};

struct ZpJointSettings {
	float point1[3];
	float point2[3];
	float axis1[3];
	float normal1[3];
	float axis2[3];
	float normal2[3];
	float limit_min;
	float limit_max;
	float motor_target;
	float max_force;
	uint8_t kind;
	uint8_t has_limits;
	uint8_t motor;
	uint8_t collide;
};

struct ZpCharacterSettings {
	float position[3];
	float rotation[4];
	float up[3];
	float max_slope;
	float step_height;
	float snap_down;
	float max_strength;
	float mass;
	uint32_t member;
	uint32_t collides;
};

struct ZpCharacterState {
	float position[3];
	float velocity[3];
	float ground_normal[3];
	uint32_t ground_body;
	uint8_t ground_state;
};

// A shape: parts placed in it (one, unless it's a compound), each with its density, and its
// index among the compound's parts (`sub` in contacts and hits).
struct Part {
	PxGeometryHolder geometry;
	PxTransform pose;
	float density;
	uint32_t sub;
};

struct ZpShape {
	std::vector<Part> parts;
};

namespace {

void Acquire(const PxGeometryHolder &g) {
	if (g.getType() == PxGeometryType::eCONVEXMESH)
		g.convexMesh().convexMesh->acquireReference();
	else if (g.getType() == PxGeometryType::eTRIANGLEMESH)
		g.triangleMesh().triangleMesh->acquireReference();
	else if (g.getType() == PxGeometryType::eHEIGHTFIELD)
		g.heightField().heightField->acquireReference();
}

void Release(const PxGeometryHolder &g) {
	if (g.getType() == PxGeometryType::eCONVEXMESH)
		g.convexMesh().convexMesh->release();
	else if (g.getType() == PxGeometryType::eTRIANGLEMESH)
		g.triangleMesh().triangleMesh->release();
	else if (g.getType() == PxGeometryType::eHEIGHTFIELD)
		g.heightField().heightField->release();
}

ZpShape *One(const PxGeometry &geometry, float density, PxTransform pose = PxTransform(PxIdentity)) {
	ZpShape *shape = new ZpShape;
	Part part;
	part.geometry.storeAny(geometry);
	part.pose = pose;
	part.density = density;
	part.sub = 0;
	shape->parts.push_back(part);
	return shape;
}

PxCookingParams Cooking() { return PxCookingParams(PxTolerancesScale()); }

PxConvexMesh *Hull(const PxVec3 *points, uint32_t count, char *error, uint32_t error_len) {
	PxConvexMeshDesc desc;
	desc.points.count = count;
	desc.points.stride = sizeof(PxVec3);
	desc.points.data = points;
	desc.flags = PxConvexFlag::eCOMPUTE_CONVEX;
	PxConvexMeshCookingResult::Enum result;
	PxConvexMesh *mesh = PxCreateConvexMesh(Cooking(), desc, gPhysics->getPhysicsInsertionCallback(), &result);
	if (mesh == nullptr)
		SetError("PhysX couldn't make a convex shape around these points (too few, or all flat?)", error, error_len);
	return mesh;
}

} // namespace

// --- Worlds.

struct Body {
	PxRigidActor *actor;
	bool kinematic;
	float gravity_scale;
	PxVec3 linear;
	PxVec3 angular;
	bool character;
};

class Contacts final : public PxSimulationEventCallback {
public:
	std::vector<ContactEvent> events;

	static uint32_t Id(const PxActor *actor) { return uint32_t(reinterpret_cast<uintptr_t>(actor->userData)); }
	static uint32_t Sub(const PxShape *shape) { return uint32_t(reinterpret_cast<uintptr_t>(shape->userData)); }

	void Push(const PxActor *a, const PxShape *sa, const PxActor *b, const PxShape *sb, bool added) {
		ContactEvent e { Id(a), Sub(sa), Id(b), Sub(sb), uint8_t(added ? 1 : 0) };
		if (std::tie(e.body2, e.sub2) < std::tie(e.body1, e.sub1)) {
			std::swap(e.body1, e.body2);
			std::swap(e.sub1, e.sub2);
		}
		events.push_back(e);
	}

	void onContact(const PxContactPairHeader &header, const PxContactPair *pairs, PxU32 count) override {
		if (header.flags & (PxContactPairHeaderFlag::eREMOVED_ACTOR_0 | PxContactPairHeaderFlag::eREMOVED_ACTOR_1))
			return;
		for (PxU32 i = 0; i < count; ++i) {
			const PxContactPair &pair = pairs[i];
			if (pair.flags & (PxContactPairFlag::eREMOVED_SHAPE_0 | PxContactPairFlag::eREMOVED_SHAPE_1))
				continue;
			if (pair.events & PxPairFlag::eNOTIFY_TOUCH_FOUND)
				Push(header.actors[0], pair.shapes[0], header.actors[1], pair.shapes[1], true);
			if (pair.events & PxPairFlag::eNOTIFY_TOUCH_LOST)
				Push(header.actors[0], pair.shapes[0], header.actors[1], pair.shapes[1], false);
		}
	}

	void onTrigger(PxTriggerPair *pairs, PxU32 count) override {
		for (PxU32 i = 0; i < count; ++i) {
			const PxTriggerPair &pair = pairs[i];
			if (pair.flags & (PxTriggerPairFlag::eREMOVED_SHAPE_TRIGGER | PxTriggerPairFlag::eREMOVED_SHAPE_OTHER))
				continue;
			bool added = pair.status == PxPairFlag::eNOTIFY_TOUCH_FOUND;
			Push(pair.triggerActor, pair.triggerShape, pair.otherActor, pair.otherShape, added);
		}
	}

	void onConstraintBreak(PxConstraintInfo *, PxU32) override {}
	void onWake(PxActor **, PxU32) override {}
	void onSleep(PxActor **, PxU32) override {}
	void onAdvance(const PxRigidBody *const *, const PxTransform *, const PxU32) override {}
};

struct ZpWorld {
	PxDefaultCpuDispatcher *dispatcher = nullptr;
	PxScene *scene = nullptr;
	// Whether bodies are simulated on the graphics card.
	bool gpu = false;
	PxControllerManager *controllers = nullptr;
	Contacts contacts;
	std::unordered_map<uint32_t, Body> bodies;
	uint32_t next = 1;
	PxVec3 gravity { 0, -9.81f, 0 };
	std::map<std::pair<float, float>, PxMaterial *> materials;

	PxMaterial *Material(float friction, float restitution) {
		auto key = std::make_pair(friction, restitution);
		auto found = materials.find(key);
		if (found != materials.end())
			return found->second;
		PxMaterial *made = gPhysics->createMaterial(friction, friction, restitution);
		made->setFrictionCombineMode(PxCombineMode::eAVERAGE);
		made->setRestitutionCombineMode(PxCombineMode::eMAX);
		materials[key] = made;
		return made;
	}

	PxRigidActor *Actor(uint32_t id) {
		auto found = bodies.find(id);
		return found == bodies.end() ? nullptr : found->second.actor;
	}

	uint32_t Register(PxRigidActor *actor, bool kinematic, float gravity_scale, bool character) {
		uint32_t id = next++;
		if (next == kNone)
			next = 1;
		actor->userData = reinterpret_cast<void *>(uintptr_t(id));
		bodies[id] = Body { actor, kinematic, gravity_scale, PxVec3(0), PxVec3(0), character };
		return id;
	}
};

// --- Characters.

struct ZpCharacter;

// What a character's move touched: the ground under it, and the bodies it pushes.
class CharacterHits final : public PxUserControllerHitReport {
public:
	ZpCharacter *character = nullptr;
	void onShapeHit(const PxControllerShapeHit &hit) override;
	void onControllerHit(const PxControllersHit &) override {}
	void onObstacleHit(const PxControllerObstacleHit &) override {}
};

// What a character's moves collide with: its layers, and no sensors.
class CharacterFilter final : public PxQueryFilterCallback {
public:
	uint32_t collides = 0xFFFFFFFF;
	PxQueryHitType::Enum preFilter(const PxFilterData &, const PxShape *shape, const PxRigidActor *, PxHitFlags &) override {
		if (shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE)
			return PxQueryHitType::eNONE;
		return (shape->getSimulationFilterData().word0 & collides) != 0 ? PxQueryHitType::eBLOCK : PxQueryHitType::eNONE;
	}
	PxQueryHitType::Enum postFilter(const PxFilterData &, const PxQueryHit &, const PxShape *, const PxRigidActor *) override { return PxQueryHitType::eBLOCK; }
};

struct ZpCharacter {
	PxController *controller;
	uint32_t id;
	PxVec3 up;
	float step_height;
	float snap_down;
	float max_strength;
	float min_up;
	CharacterHits hits;
	CharacterFilter filter;
	// This move's velocity, and what it found.
	PxVec3 velocity { 0 };
	bool grounded = false;
	PxVec3 ground_normal { 0 };
	uint32_t ground_body = kNone;
	float ground_up = -1.0f;
	std::vector<PxRigidDynamic *> pushed;
};

void CharacterHits::onShapeHit(const PxControllerShapeHit &hit) {
	ZpCharacter &c = *character;
	PxVec3 normal = hit.worldNormal;
	float up = normal.dot(c.up);
	if (up > c.ground_up && up > 0.0f) {
		c.ground_up = up;
		c.ground_normal = normal;
		c.ground_body = Contacts::Id(hit.actor);
	}
	// A dynamic body it walks into moves along at least as fast (as z3d's other engines push).
	PxRigidDynamic *body = hit.actor->is<PxRigidDynamic>();
	if (body == nullptr || c.max_strength <= 0.0f || (body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC))
		return;
	if (std::find(c.pushed.begin(), c.pushed.end(), body) != c.pushed.end())
		return;
	PxVec3 into = -(normal - c.up * up);
	if (into.magnitudeSquared() < 1e-8f)
		return;
	into.normalize();
	float shortfall = c.velocity.dot(into) - body->getLinearVelocity().dot(into);
	if (shortfall > 0.0f) {
		body->addForce(into * (shortfall * body->getMass()), PxForceMode::eIMPULSE);
		c.pushed.push_back(body);
	}
}

namespace {

// --- Queries: z3d's layers, excluded bodies, and sensors only when asked.

class QueryFilter final : public PxQueryFilterCallback {
public:
	QueryFilter(const ZpQueryFilter &filter, PxQueryHitType::Enum kind) : filter(filter), kind(kind) {}
	PxQueryHitType::Enum preFilter(const PxFilterData &, const PxShape *shape, const PxRigidActor *actor, PxHitFlags &) override {
		if ((shape->getSimulationFilterData().word0 & filter.layers) == 0)
			return PxQueryHitType::eNONE;
		if (filter.include_sensors == 0 && (shape->getFlags() & PxShapeFlag::eTRIGGER_SHAPE))
			return PxQueryHitType::eNONE;
		uint32_t id = Contacts::Id(actor);
		for (uint32_t i = 0; i < filter.exclude_len; ++i)
			if (filter.exclude[i] == id)
				return PxQueryHitType::eNONE;
		return kind;
	}
	PxQueryHitType::Enum postFilter(const PxFilterData &, const PxQueryHit &, const PxShape *, const PxRigidActor *) override { return kind; }

private:
	const ZpQueryFilter &filter;
	PxQueryHitType::Enum kind;
};

PxQueryFilterData QueryData() { return PxQueryFilterData(PxQueryFlag::eSTATIC | PxQueryFlag::eDYNAMIC | PxQueryFlag::ePREFILTER); }

// A ray's or sweep's hit (each is a location hit on an actor's shape).
template <typename Hit> void Fill(const Hit &hit, ZpHit &out) {
	out.body = Contacts::Id(hit.actor);
	out.sub = Contacts::Sub(hit.shape);
	out.distance = hit.distance;
	Out(hit.position, out.point);
	Out(hit.normal, out.normal);
}

// A joint's frame from its axis and a direction across it: X along the axis (PhysX's joints
// turn around and slide along X), Y across.
PxQuat Frame(PxVec3 axis, PxVec3 normal) {
	PxVec3 x = axis.getNormalized();
	PxVec3 y = normal - x * normal.dot(x);
	if (y.magnitudeSquared() < 1e-8f)
		y = PxAbs(x.x) < 0.9f ? PxVec3(1, 0, 0).cross(x) : PxVec3(0, 1, 0).cross(x);
	y.normalize();
	PxVec3 z = x.cross(y);
	return PxQuat(PxMat33(x, y, z)).getNormalized();
}

void Wake(PxRigidActor *actor) {
	if (PxRigidDynamic *body = actor ? actor->is<PxRigidDynamic>() : nullptr)
		if (!(body->getRigidBodyFlags() & PxRigidBodyFlag::eKINEMATIC) && body->getScene() != nullptr)
			body->wakeUp();
}

} // namespace

struct ZpJoint {
	PxJoint *joint;
	PxRigidActor *actor1;
	PxRigidActor *actor2;
};

extern "C" {

// --- Shapes. Each returns a new shape (release it with zp_shape_release) or null, with the
// reason in `error`.

ZpShape *zp_shape_sphere(float radius, float density) {
	Start();
	return One(PxSphereGeometry(radius), density);
}

ZpShape *zp_shape_box(float hx, float hy, float hz, float density) {
	Start();
	return One(PxBoxGeometry(hx, hy, hz), density);
}

ZpShape *zp_shape_capsule(float half_length, float radius, float density) {
	Start();
	return One(PxCapsuleGeometry(radius, std::max(half_length, 1e-4f)), density, PxTransform(kUpright));
}

// PhysX has no cylinder: the convex shape around two rings of points.
ZpShape *zp_shape_cylinder(float half_height, float radius, float density) {
	Start();
	std::vector<PxVec3> points;
	const int n = 32;
	for (int i = 0; i < n; ++i) {
		float angle = 2.0f * PxPi * float(i) / float(n);
		PxVec3 ring(std::cos(angle) * radius, 0.0f, std::sin(angle) * radius);
		points.push_back(ring + PxVec3(0, half_height, 0));
		points.push_back(ring - PxVec3(0, half_height, 0));
	}
	PxConvexMesh *mesh = Hull(points.data(), uint32_t(points.size()), nullptr, 0);
	if (mesh == nullptr)
		return nullptr;
	ZpShape *shape = One(PxConvexMeshGeometry(mesh), density);
	mesh->release();
	return shape;
}

ZpShape *zp_shape_convex_hull(const float *points, uint32_t count, float density, char *error, uint32_t error_len) {
	Start();
	std::vector<PxVec3> list;
	for (uint32_t i = 0; i < count; ++i)
		list.push_back(V(points + 3 * i));
	PxConvexMesh *mesh = Hull(list.data(), count, error, error_len);
	if (mesh == nullptr)
		return nullptr;
	ZpShape *shape = One(PxConvexMeshGeometry(mesh), density);
	mesh->release();
	return shape;
}

ZpShape *zp_shape_mesh(const float *vertices, uint32_t vertex_count, const uint32_t *triangles, uint32_t triangle_count, char *error, uint32_t error_len) {
	Start();
	PxTriangleMeshDesc desc;
	desc.points.count = vertex_count;
	desc.points.stride = 3 * sizeof(float);
	desc.points.data = vertices;
	desc.triangles.count = triangle_count;
	desc.triangles.stride = 3 * sizeof(uint32_t);
	desc.triangles.data = triangles;
	PxTriangleMeshCookingResult::Enum result;
	PxTriangleMesh *mesh = PxCreateTriangleMesh(Cooking(), desc, gPhysics->getPhysicsInsertionCallback(), &result);
	if (mesh == nullptr) {
		SetError("PhysX couldn't make a triangle mesh of these triangles", error, error_len);
		return nullptr;
	}
	ZpShape *shape = One(PxTriangleMeshGeometry(mesh), 1.0f);
	mesh->release();
	return shape;
}

// Ground from a grid of heights, as zj_shape_heightfield in z3d_jolt.cpp: `columns` samples
// along X by `rows` along Z, row after row, `sx` and `sz` apart, heights times `sy`, the grid
// centred in X and Z, `holes` (null for none) a byte per sample. PhysX differs in four ways,
// made up for here: its rows run along X and its columns along Z (z3d's the other way round);
// its grid starts at a corner, so the shape is moved to centre it; its holes are triangles
// with the hole material, so each triangle a hole sample is a corner of gets it; and its
// heights are 16-bit whole numbers times a height scale, so each height is kept to within a
// 65535th of the height range, measured from the range's middle (the shape is moved up to it).
ZpShape *zp_shape_heightfield(const float *heights, const uint8_t *holes, uint32_t columns, uint32_t rows, float sx, float sy, float sz, char *error, uint32_t error_len) {
	Start();
	const size_t count = size_t(columns) * rows;
	auto hole = [&](uint32_t column, uint32_t row) { return holes != nullptr && holes[size_t(row) * columns + column] != 0; };
	float low = heights[0], high = heights[0];
	for (size_t i = 1; i < count; ++i) {
		low = std::min(low, heights[i]);
		high = std::max(high, heights[i]);
	}
	const float middle = 0.5f * (low + high);
	// PhysX refuses height scales below its smallest.
	const float step = std::max((high - low) / 65534.0f, PX_MIN_HEIGHTFIELD_Y_SCALE / sy);
	std::vector<PxHeightFieldSample> samples(count);
	for (uint32_t column = 0; column < columns; ++column)
		for (uint32_t row = 0; row < rows; ++row) {
			PxHeightFieldSample &sample = samples[size_t(column) * rows + row];
			float height = std::round((heights[size_t(row) * columns + column] - middle) / step);
			sample.height = PxI16(std::min(std::max(height, -32767.0f), 32767.0f));
			// The square this sample is the first corner of: PhysX's first triangle is the one
			// on the diagonal's +X side, its second the one on the +Z side.
			bool x_gone = false, z_gone = false;
			if (column + 1 < columns && row + 1 < rows) {
				bool on_diagonal = hole(column, row) || hole(column + 1, row + 1);
				x_gone = on_diagonal || hole(column + 1, row);
				z_gone = on_diagonal || hole(column, row + 1);
			}
			sample.materialIndex0 = PxU8(x_gone ? PxHeightFieldMaterial::eHOLE : 0);
			sample.materialIndex1 = PxU8(z_gone ? PxHeightFieldMaterial::eHOLE : 0);
			// Split along the diagonal from this sample to the opposite one, as z3d does.
			sample.setTessFlag();
		}
	PxHeightFieldDesc desc;
	desc.format = PxHeightFieldFormat::eS16_TM;
	desc.nbRows = columns;
	desc.nbColumns = rows;
	desc.samples.data = samples.data();
	desc.samples.stride = sizeof(PxHeightFieldSample);
	PxHeightField *field = PxCreateHeightField(desc, gPhysics->getPhysicsInsertionCallback());
	if (field == nullptr) {
		SetError("PhysX couldn't make a heightfield of these heights", error, error_len);
		return nullptr;
	}
	PxHeightFieldGeometry geometry(field, PxMeshGeometryFlags(), step * sy, sx, sz);
	PxTransform centred(PxVec3(-0.5f * float(columns - 1) * sx, middle * sy, -0.5f * float(rows - 1) * sz));
	// The shape keeps the reference PhysX made the heightfield with; it's released with it.
	return One(geometry, 1.0f, centred);
}

// This shape, scaled. Spheres and capsules scale by their largest factor (PhysX can't
// stretch them).
ZpShape *zp_shape_scaled(const ZpShape *shape, float sx, float sy, float sz) {
	ZpShape *scaled = new ZpShape;
	PxVec3 scale(std::fabs(sx), std::fabs(sy), std::fabs(sz));
	float largest = std::max(scale.x, std::max(scale.y, scale.z));
	for (Part part : shape->parts) {
		part.pose.p = part.pose.p.multiply(PxVec3(sx, sy, sz));
		PxGeometryHolder &g = part.geometry;
		switch (g.getType()) {
		case PxGeometryType::eSPHERE:
			g.sphere().radius *= largest;
			break;
		case PxGeometryType::eBOX: {
			PxVec3 local = part.pose.q.rotateInv(scale);
			g.box().halfExtents = g.box().halfExtents.multiply(PxVec3(std::fabs(local.x), std::fabs(local.y), std::fabs(local.z)));
			break;
		}
		case PxGeometryType::eCAPSULE:
			g.capsule().radius *= largest;
			g.capsule().halfHeight *= largest;
			break;
		case PxGeometryType::eCONVEXMESH:
			g.convexMesh().scale.scale = g.convexMesh().scale.scale.multiply(scale);
			break;
		case PxGeometryType::eTRIANGLEMESH:
			g.triangleMesh().scale.scale = g.triangleMesh().scale.scale.multiply(scale);
			break;
		case PxGeometryType::eHEIGHTFIELD:
			g.heightField().rowScale *= scale.x;
			g.heightField().heightScale *= scale.y;
			g.heightField().columnScale *= scale.z;
			break;
		default:
			break;
		}
		Acquire(part.geometry);
		scaled->parts.push_back(part);
	}
	return scaled;
}

ZpShape *zp_shape_compound(const ZpShape *const *shapes, const float *positions, const float *rotations, uint32_t count, char *error, uint32_t error_len) {
	if (count == 0) {
		SetError("a compound shape needs at least one part", error, error_len);
		return nullptr;
	}
	ZpShape *compound = new ZpShape;
	for (uint32_t i = 0; i < count; ++i) {
		PxTransform place(V(positions + 3 * i), Q(rotations + 4 * i));
		for (Part part : shapes[i]->parts) {
			part.pose = place * part.pose;
			part.sub = i;
			Acquire(part.geometry);
			compound->parts.push_back(part);
		}
	}
	return compound;
}

void zp_shape_release(ZpShape *shape) {
	for (const Part &part : shape->parts)
		Release(part.geometry);
	delete shape;
}

// --- Worlds.

// A world on the CPU, or with `gpu` on an NVIDIA graphics card when this computer has one
// that can (otherwise on the CPU all the same: `zp_world_on_gpu` says which).
ZpWorld *zp_world_create_on(uint32_t, uint32_t threads, uint8_t gpu) {
	Start();
	ZpWorld *world = new ZpWorld;
	world->dispatcher = PxDefaultCpuDispatcherCreate(threads);
	PxSceneDesc desc(gPhysics->getTolerancesScale());
	desc.gravity = world->gravity;
	desc.cpuDispatcher = world->dispatcher;
	desc.filterShader = Filter;
	desc.simulationEventCallback = &world->contacts;
	desc.flags |= PxSceneFlag::eENABLE_CCD | PxSceneFlag::eENABLE_ENHANCED_DETERMINISM;
	// Pairs of static and kinematic bodies reach the filter, so sensors can sense them.
	desc.staticKineFilteringMode = PxPairFilteringMode::eKEEP;
	desc.kineKineFilteringMode = PxPairFilteringMode::eKEEP;
#if Z3D_PHYSX_GPU
	PxCudaContextManager *cuda = gpu != 0 ? Cuda() : nullptr;
	if (cuda != nullptr) {
		PxSceneDesc on_gpu = desc;
		on_gpu.cudaContextManager = cuda;
		on_gpu.flags |= PxSceneFlag::eENABLE_GPU_DYNAMICS;
		on_gpu.broadPhaseType = PxBroadPhaseType::eGPU;
		gErrors.quiet = true;
		world->scene = gPhysics->createScene(on_gpu);
		gErrors.quiet = false;
		world->gpu = world->scene != nullptr;
	}
#else
	(void)gpu;
#endif
	if (world->scene == nullptr)
		world->scene = gPhysics->createScene(desc);
	world->controllers = PxCreateControllerManager(*world->scene);
	return world;
}

ZpWorld *zp_world_create(uint32_t max_bodies, uint32_t threads) { return zp_world_create_on(max_bodies, threads, 0); }

// 1 when the world's bodies are simulated on the graphics card.
uint8_t zp_world_on_gpu(const ZpWorld *world) { return world->gpu ? 1 : 0; }

// The graphics card physics runs on (its name, cut to fit `out`), or an empty string when
// there's none physics can use. Returns the name's length.
uint32_t zp_gpu_name(char *out, uint32_t out_len) {
	const char *name = "";
#if Z3D_PHYSX_GPU
	Start();
	PxCudaContextManager *cuda = Cuda();
	if (cuda != nullptr)
		name = cuda->getDeviceName();
#endif
	SetError(name, out, out_len);
	return uint32_t(std::strlen(name));
}

void zp_world_destroy(ZpWorld *world) {
	world->controllers->release();
	for (auto &entry : world->bodies)
		if (!entry.second.character)
			entry.second.actor->release();
	world->scene->release();
	world->dispatcher->release();
	for (auto &entry : world->materials)
		entry.second->release();
	delete world;
}

void zp_world_set_gravity(ZpWorld *world, float x, float y, float z) {
	world->gravity = PxVec3(x, y, z);
	world->scene->setGravity(world->gravity);
}

void zp_world_optimize(ZpWorld *) {}

// One step of `dt` seconds. Returns 0 (PhysX reports problems through its error callback).
uint32_t zp_world_step(ZpWorld *world, float dt) {
	for (auto &entry : world->bodies) {
		Body &body = entry.second;
		PxRigidDynamic *dynamic = body.actor->is<PxRigidDynamic>();
		if (dynamic == nullptr || body.character)
			continue;
		if (body.kinematic) {
			// Kinematic bodies move by their velocity, as in z3d's other engines.
			if (body.linear.isZero() && body.angular.isZero())
				continue;
			PxTransform pose = dynamic->getGlobalPose();
			pose.p += body.linear * dt;
			float turn = body.angular.magnitude() * dt;
			if (turn > 0.0f)
				pose.q = (PxQuat(turn, body.angular.getNormalized()) * pose.q).getNormalized();
			dynamic->setKinematicTarget(pose);
		} else if (body.gravity_scale != 1.0f && body.gravity_scale != 0.0f && !dynamic->isSleeping()) {
			dynamic->addForce(world->gravity * body.gravity_scale, PxForceMode::eACCELERATION);
		}
	}
	world->scene->simulate(dt);
	world->scene->fetchResults(true);
	return 0;
}

// Contacts that started (`added` 1) or ended (0) since the last call, up to `capacity`.
uint32_t zp_world_contact_events(ZpWorld *world, ContactEvent *out, uint32_t capacity) {
	std::vector<ContactEvent> &events = world->contacts.events;
	std::stable_sort(events.begin(), events.end(), [](const ContactEvent &a, const ContactEvent &b) {
		return std::tie(a.body1, a.sub1, a.body2, a.sub2) < std::tie(b.body1, b.sub1, b.body2, b.sub2);
	});
	uint32_t n = std::min(capacity, uint32_t(events.size()));
	std::copy(events.begin(), events.begin() + n, out);
	events.erase(events.begin(), events.begin() + n);
	return n;
}

// --- Bodies.

uint32_t zp_body_add(ZpWorld *world, const ZpShape *shape, const ZpBodySettings *s) {
	PxTransform pose(V(s->position), Q(s->rotation));
	bool moving = s->motion != 0;
	bool kinematic = s->motion == 1;
	PxRigidActor *actor = moving ? static_cast<PxRigidActor *>(gPhysics->createRigidDynamic(pose)) : static_cast<PxRigidActor *>(gPhysics->createRigidStatic(pose));
	PxMaterial *material = world->Material(s->friction, s->restitution);
	PxFilterData filter(s->member, s->collides, s->ccd ? 1u : 0u, 0);
	std::vector<float> densities;
	for (const Part &part : shape->parts) {
		PxShape *made = PxRigidActorExt::createExclusiveShape(*actor, part.geometry.any(), *material);
		if (made == nullptr)
			continue;
		made->setLocalPose(part.pose);
		made->setSimulationFilterData(filter);
		made->setQueryFilterData(filter);
		made->userData = reinterpret_cast<void *>(uintptr_t(part.sub));
		if (s->sensor) {
			made->setFlag(PxShapeFlag::eSIMULATION_SHAPE, false);
			made->setFlag(PxShapeFlag::eTRIGGER_SHAPE, true);
		}
		densities.push_back(part.density);
	}
	if (PxRigidDynamic *body = actor->is<PxRigidDynamic>()) {
		if (kinematic) {
			body->setRigidBodyFlag(PxRigidBodyFlag::eKINEMATIC, true);
		} else if (s->mass > 0.0f) {
			PxRigidBodyExt::setMassAndUpdateInertia(*body, s->mass);
		} else {
			PxRigidBodyExt::updateMassAndInertia(*body, densities.data(), PxU32(densities.size()));
		}
		body->setLinearDamping(s->linear_damping);
		body->setAngularDamping(s->angular_damping);
		if (s->gravity_scale != 1.0f)
			body->setActorFlag(PxActorFlag::eDISABLE_GRAVITY, true);
		if (s->ccd && !kinematic)
			body->setRigidBodyFlag(PxRigidBodyFlag::eENABLE_CCD, true);
		PxRigidDynamicLockFlags locks;
		const PxRigidDynamicLockFlag::Enum each[6] = {
			PxRigidDynamicLockFlag::eLOCK_LINEAR_X, PxRigidDynamicLockFlag::eLOCK_LINEAR_Y, PxRigidDynamicLockFlag::eLOCK_LINEAR_Z,
			PxRigidDynamicLockFlag::eLOCK_ANGULAR_X, PxRigidDynamicLockFlag::eLOCK_ANGULAR_Y, PxRigidDynamicLockFlag::eLOCK_ANGULAR_Z,
		};
		for (int i = 0; i < 6; ++i)
			if ((s->allowed_dofs & (1 << i)) == 0)
				locks |= each[i];
		body->setRigidDynamicLockFlags(locks);
		if (!kinematic) {
			body->setLinearVelocity(V(s->linear_velocity));
			body->setAngularVelocity(V(s->angular_velocity));
		}
	}
	world->scene->addActor(*actor);
	uint32_t id = world->Register(actor, kinematic, s->gravity_scale, false);
	if (kinematic) {
		Body &body = world->bodies[id];
		body.linear = V(s->linear_velocity);
		body.angular = V(s->angular_velocity);
	}
	return id;
}

void zp_body_remove(ZpWorld *world, uint32_t id) {
	auto found = world->bodies.find(id);
	if (found == world->bodies.end() || found->second.character)
		return;
	world->scene->removeActor(*found->second.actor);
	found->second.actor->release();
	world->bodies.erase(found);
}

void zp_body_set_transform(ZpWorld *world, uint32_t id, const float *position, const float *rotation) {
	if (PxRigidActor *actor = world->Actor(id))
		actor->setGlobalPose(PxTransform(V(position), Q(rotation)));
}

void zp_body_set_velocity(ZpWorld *world, uint32_t id, const float *linear, const float *angular) {
	auto found = world->bodies.find(id);
	if (found == world->bodies.end())
		return;
	Body &body = found->second;
	if (body.kinematic) {
		body.linear = V(linear);
		body.angular = V(angular);
	} else if (PxRigidDynamic *dynamic = body.actor->is<PxRigidDynamic>()) {
		dynamic->setLinearVelocity(V(linear));
		dynamic->setAngularVelocity(V(angular));
	}
}

void zp_body_add_force(ZpWorld *world, uint32_t id, const float *force, const float *torque) {
	if (PxRigidDynamic *body = world->Actor(id) ? world->Actor(id)->is<PxRigidDynamic>() : nullptr) {
		body->addForce(V(force), PxForceMode::eFORCE);
		body->addTorque(V(torque), PxForceMode::eFORCE);
	}
}

void zp_body_add_impulse(ZpWorld *world, uint32_t id, const float *impulse, const float *point, const float *angular) {
	PxRigidDynamic *body = world->Actor(id) ? world->Actor(id)->is<PxRigidDynamic>() : nullptr;
	if (body == nullptr)
		return;
	if (point != nullptr)
		PxRigidBodyExt::addForceAtPos(*body, V(impulse), V(point), PxForceMode::eIMPULSE);
	else
		body->addForce(V(impulse), PxForceMode::eIMPULSE);
	if (!V(angular).isZero())
		body->addTorque(V(angular), PxForceMode::eIMPULSE);
}

void zp_body_state(ZpWorld *world, uint32_t id, float *position, float *rotation, float *linear, float *angular) {
	auto found = world->bodies.find(id);
	if (found == world->bodies.end())
		return;
	const Body &body = found->second;
	PxTransform pose = body.actor->getGlobalPose();
	Out(pose.p, position);
	rotation[0] = pose.q.x;
	rotation[1] = pose.q.y;
	rotation[2] = pose.q.z;
	rotation[3] = pose.q.w;
	PxRigidDynamic *dynamic = body.actor->is<PxRigidDynamic>();
	Out(body.kinematic || dynamic == nullptr ? body.linear : dynamic->getLinearVelocity(), linear);
	Out(body.kinematic || dynamic == nullptr ? body.angular : dynamic->getAngularVelocity(), angular);
}

// --- Queries. A ray's direction has the ray's length.

bool zp_cast_ray(ZpWorld *world, const float *origin, const float *direction, const ZpQueryFilter *filter, ZpHit *hit) {
	PxVec3 along = V(direction);
	float length = along.magnitude();
	if (length <= 0.0f)
		return false;
	PxRaycastBuffer found;
	QueryFilter callback(*filter, PxQueryHitType::eBLOCK);
	if (!world->scene->raycast(V(origin), along / length, length, found, PxHitFlag::eDEFAULT, QueryData(), &callback) || !found.hasBlock)
		return false;
	Fill(found.block, *hit);
	return true;
}

// Every hit, up to `capacity`, nearest first. Returns how many there are in all.
uint32_t zp_cast_ray_all(ZpWorld *world, const float *origin, const float *direction, const ZpQueryFilter *filter, ZpHit *out, uint32_t capacity) {
	PxVec3 along = V(direction);
	float length = along.magnitude();
	if (length <= 0.0f)
		return 0;
	std::vector<PxRaycastHit> touches(1024);
	PxRaycastBuffer found(touches.data(), PxU32(touches.size()));
	QueryFilter callback(*filter, PxQueryHitType::eTOUCH);
	world->scene->raycast(V(origin), along / length, length, found, PxHitFlag::eDEFAULT, QueryData(), &callback);
	std::vector<PxRaycastHit> hits(found.touches, found.touches + found.nbTouches);
	std::sort(hits.begin(), hits.end(), [](const PxRaycastHit &a, const PxRaycastHit &b) { return a.distance < b.distance; });
	uint32_t n = uint32_t(hits.size());
	for (uint32_t i = 0; i < n && i < capacity; ++i)
		Fill(hits[i], out[i]);
	return n;
}

// A shape moving along `direction` (with the move's length): what it touches first. A
// compound shape is cast as its first part.
bool zp_cast_shape(ZpWorld *world, const ZpShape *shape, const float *position, const float *rotation, const float *direction, const ZpQueryFilter *filter, ZpHit *hit) {
	PxVec3 along = V(direction);
	float length = along.magnitude();
	if (length <= 0.0f || shape->parts.empty())
		return false;
	const Part &part = shape->parts[0];
	PxTransform pose = PxTransform(V(position), Q(rotation)) * part.pose;
	PxSweepBuffer found;
	QueryFilter callback(*filter, PxQueryHitType::eBLOCK);
	if (!world->scene->sweep(part.geometry.any(), pose, along / length, length, found, PxHitFlag::eDEFAULT, QueryData(), &callback) || !found.hasBlock)
		return false;
	Fill(found.block, *hit);
	return true;
}

// The colliders overlapping a shape, up to `capacity`. Returns how many there are in all.
uint32_t zp_overlaps(ZpWorld *world, const ZpShape *shape, const float *position, const float *rotation, const ZpQueryFilter *filter, ZpHit *out, uint32_t capacity) {
	std::vector<std::pair<uint32_t, uint32_t>> found;
	PxTransform place(V(position), Q(rotation));
	for (const Part &part : shape->parts) {
		std::vector<PxOverlapHit> touches(1024);
		PxOverlapBuffer buffer(touches.data(), PxU32(touches.size()));
		QueryFilter callback(*filter, PxQueryHitType::eTOUCH);
		world->scene->overlap(part.geometry.any(), place * part.pose, buffer, QueryData(), &callback);
		for (PxU32 i = 0; i < buffer.nbTouches; ++i)
			found.emplace_back(Contacts::Id(buffer.touches[i].actor), Contacts::Sub(buffer.touches[i].shape));
	}
	std::sort(found.begin(), found.end());
	found.erase(std::unique(found.begin(), found.end()), found.end());
	uint32_t n = uint32_t(found.size());
	for (uint32_t i = 0; i < n && i < capacity; ++i) {
		out[i] = ZpHit {};
		out[i].body = found[i].first;
		out[i].sub = found[i].second;
	}
	return n;
}

// --- Joints. `body1` may be 0xFFFFFFFF: the world. Returns null if a body isn't there.

ZpJoint *zp_joint_add(ZpWorld *world, uint32_t body1, uint32_t body2, const ZpJointSettings *s) {
	PxRigidActor *actor1 = body1 == kNone ? nullptr : world->Actor(body1);
	PxRigidActor *actor2 = world->Actor(body2);
	if (actor2 == nullptr || (body1 != kNone && actor1 == nullptr))
		return nullptr;
	PxTransform world1(V(s->point1), Frame(V(s->axis1), V(s->normal1)));
	PxTransform world2(V(s->point2), Frame(V(s->axis2), V(s->normal2)));
	PxTransform local1 = actor1 ? actor1->getGlobalPose().getInverse() * world1 : world1;
	PxTransform local2 = actor2->getGlobalPose().getInverse() * world2;
	PxJoint *joint = nullptr;
	switch (s->kind) {
	case 1:
	case 2: {
		// Hinges and sliders are PhysX's six-way joint, whose drive holds a target as well
		// as a speed.
		bool hinge = s->kind == 1;
		PxD6Joint *d6 = PxD6JointCreate(*gPhysics, actor1, local1, actor2, local2);
		if (d6 == nullptr)
			return nullptr;
		PxD6Axis::Enum axis = hinge ? PxD6Axis::eTWIST : PxD6Axis::eX;
		d6->setMotion(axis, s->has_limits ? PxD6Motion::eLIMITED : PxD6Motion::eFREE);
		if (s->has_limits) {
			if (hinge)
				d6->setTwistLimit(PxJointAngularLimitPair(s->limit_min, s->limit_max));
			else
				d6->setLinearLimit(PxD6Axis::eX, PxJointLinearLimitPair(gPhysics->getTolerancesScale(), s->limit_min, s->limit_max));
		}
		if (s->motor != 0) {
			const float omega = 2.0f * PxPi * 5.0f;
			bool position = s->motor == 2;
			PxD6JointDrive drive(position ? omega * omega : 0.0f, position ? 2.0f * omega : 1.0e4f, s->max_force, true);
			d6->setDrive(hinge ? PxD6Drive::eTWIST : PxD6Drive::eX, drive);
			if (position)
				d6->setDrivePosition(hinge ? PxTransform(PxQuat(s->motor_target, PxVec3(1, 0, 0))) : PxTransform(PxVec3(s->motor_target, 0, 0)));
			// PhysX turns its hinge drive the other way round from z3d (and its other
			// engines); sliders agree.
			else if (hinge)
				d6->setDriveVelocity(PxVec3(0), PxVec3(-s->motor_target, 0, 0));
			else
				d6->setDriveVelocity(PxVec3(s->motor_target, 0, 0), PxVec3(0));
		}
		joint = d6;
		break;
	}
	case 3:
		joint = PxSphericalJointCreate(*gPhysics, actor1, local1, actor2, local2);
		break;
	case 4: {
		PxDistanceJoint *distance = PxDistanceJointCreate(*gPhysics, actor1, local1, actor2, local2);
		if (distance != nullptr) {
			distance->setMinDistance(s->limit_min);
			distance->setMaxDistance(s->limit_max);
			distance->setDistanceJointFlags(PxDistanceJointFlag::eMIN_DISTANCE_ENABLED | PxDistanceJointFlag::eMAX_DISTANCE_ENABLED);
		}
		joint = distance;
		break;
	}
	default:
		joint = PxFixedJointCreate(*gPhysics, actor1, local1, actor2, local2);
		break;
	}
	if (joint == nullptr)
		return nullptr;
	joint->setConstraintFlag(PxConstraintFlag::eCOLLISION_ENABLED, s->collide != 0);
	Wake(actor1);
	Wake(actor2);
	return new ZpJoint { joint, actor1, actor2 };
}

void zp_joint_remove(ZpWorld *, ZpJoint *joint) {
	// Bodies a joint held still may be asleep: wake them, so they move on their own again.
	Wake(joint->actor1);
	Wake(joint->actor2);
	joint->joint->release();
	delete joint;
}

// --- Characters: PhysX's character controller (a capsule, or a box), with an actor queries
// and other bodies see. Update characters between steps, one at a time.

ZpCharacter *zp_character_add(ZpWorld *world, const ZpShape *shape, const ZpCharacterSettings *s, uint32_t *inner_body) {
	PxVec3 up = V(s->up).getNormalized();
	PxMaterial *material = world->Material(0.5f, 0.0f);
	ZpCharacter *c = new ZpCharacter;
	c->hits.character = c;
	c->up = up;
	c->step_height = s->step_height;
	c->snap_down = s->snap_down;
	c->max_strength = s->max_strength;
	c->min_up = std::cos(s->max_slope) - 1e-4f;
	c->filter.collides = s->collides;
	PxExtendedVec3 position(s->position[0], s->position[1], s->position[2]);
	const PxGeometryHolder *g = shape->parts.empty() ? nullptr : &shape->parts[0].geometry;
	PxController *controller = nullptr;
	if (g != nullptr && g->getType() == PxGeometryType::eBOX) {
		PxBoxControllerDesc desc;
		desc.halfHeight = g->box().halfExtents.y;
		desc.halfSideExtent = g->box().halfExtents.x;
		desc.halfForwardExtent = g->box().halfExtents.z;
		desc.position = position;
		desc.upDirection = up;
		desc.slopeLimit = std::cos(s->max_slope);
		desc.stepOffset = s->step_height;
		desc.contactOffset = 0.01f;
		desc.material = material;
		desc.reportCallback = &c->hits;
		controller = world->controllers->createController(desc);
	} else {
		// Capsules; spheres are capsules with no straight part; other shapes, the capsule
		// around them.
		float radius = 0.5f, half = 0.5f;
		if (g != nullptr && g->getType() == PxGeometryType::eCAPSULE) {
			radius = g->capsule().radius;
			half = g->capsule().halfHeight;
		} else if (g != nullptr && g->getType() == PxGeometryType::eSPHERE) {
			radius = g->sphere().radius;
			half = 0.0f;
		}
		PxCapsuleControllerDesc desc;
		desc.radius = radius;
		desc.height = std::max(2.0f * half, 1e-3f);
		desc.climbingMode = PxCapsuleClimbingMode::eCONSTRAINED;
		desc.position = position;
		desc.upDirection = up;
		desc.slopeLimit = std::cos(s->max_slope);
		desc.stepOffset = std::min(s->step_height, desc.height + 2.0f * radius - 1e-3f);
		desc.contactOffset = 0.01f;
		desc.material = material;
		desc.reportCallback = &c->hits;
		controller = world->controllers->createController(desc);
	}
	c->controller = controller;
	PxRigidDynamic *actor = controller->getActor();
	PxShape *shapes[8];
	PxU32 n = actor->getShapes(shapes, 8);
	for (PxU32 i = 0; i < n; ++i) {
		PxFilterData filter(s->member, s->collides, 0, 0);
		shapes[i]->setSimulationFilterData(filter);
		shapes[i]->setQueryFilterData(filter);
		shapes[i]->userData = nullptr;
	}
	c->id = world->Register(actor, true, 0.0f, true);
	*inner_body = c->id;
	return c;
}

void zp_character_remove(ZpWorld *world, ZpCharacter *c) {
	world->bodies.erase(c->id);
	c->controller->release();
	delete c;
}

void zp_character_set_position(ZpWorld *, ZpCharacter *c, const float *position) {
	c->controller->setPosition(PxExtendedVec3(position[0], position[1], position[2]));
}

void zp_character_update(ZpWorld *, ZpCharacter *c, float dt, const float *velocity, const float *, ZpCharacterState *out) {
	bool was_grounded = c->grounded;
	c->velocity = V(velocity);
	c->ground_up = -1.0f;
	c->ground_body = kNone;
	c->ground_normal = PxVec3(0);
	c->pushed.clear();
	PxFilterData data(c->filter.collides, 0, 0, 0);
	PxControllerFilters filters(&data, &c->filter);
	PxControllerCollisionFlags flags = c->controller->move(c->velocity * dt, 1e-5f, dt, filters);
	bool down = flags & PxControllerCollisionFlag::eCOLLISION_DOWN;
	// Keeping to the ground going down slopes and steps: down as far as `snap_down`, kept
	// only if that lands on something.
	if (!down && was_grounded && c->velocity.dot(c->up) <= 0.0f && c->snap_down > 0.0f) {
		PxExtendedVec3 before = c->controller->getPosition();
		PxControllerCollisionFlags snapped = c->controller->move(-c->up * c->snap_down, 1e-5f, dt, filters);
		if (snapped & PxControllerCollisionFlag::eCOLLISION_DOWN)
			down = true;
		else
			c->controller->setPosition(before);
	}
	c->grounded = down && c->ground_up >= c->min_up;
	PxExtendedVec3 position = c->controller->getPosition();
	out->position[0] = float(position.x);
	out->position[1] = float(position.y);
	out->position[2] = float(position.z);
	Out(c->velocity, out->velocity);
	Out(c->ground_normal, out->ground_normal);
	out->ground_body = c->grounded ? c->ground_body : kNone;
	out->ground_state = c->grounded ? 0 : (down ? 1 : 3);
}

} // extern "C"
