// z3d's C interface to Recast and Detour: building navmesh tiles from triangles, navmeshes made
// of tiles, path and point queries, and crowds of agents steering around each other.

#include <cfloat>
#include <cmath>
#include <cstring>
#include <new>

#include "DetourCommon.h"
#include "DetourCrowd.h"
#include "DetourNavMesh.h"
#include "DetourNavMeshBuilder.h"
#include "DetourNavMeshQuery.h"
#include "Recast.h"

extern "C" {

struct Z3dNavConfig {
    float cell_size;
    float cell_height;
    float agent_radius;
    float agent_height;
    float agent_climb;
    float agent_slope;
    int tile_cells;
    int tile_x;
    int tile_y;
    float bmin[3];
    float bmax[3];
};

// A box marking an area (0: not walkable, cut out).
struct Z3dNavAreaBox {
    float bmin[3];
    float bmax[3];
    unsigned char area;
};

// A link between two places the mesh doesn't join (a jump, a ladder).
struct Z3dNavLink {
    float start[3];
    float end[3];
    float radius;
    unsigned char both_ways;
    unsigned char area;
    unsigned int user_id;
};

struct Z3dNavFilter {
    float costs[16];
    unsigned short include;
};

struct Z3dAgentParams {
    float radius;
    float height;
    float max_speed;
    float max_accel;
    float separation;
    unsigned char avoid;
};

struct Z3dAgentInfo {
    float pos[3];
    float vel[3];
    float target[3];
    int state;
    int target_state;
    int corners;
    float corner[4 * 3];
    unsigned char partial;
    unsigned char active;
};

}  // extern "C"

static const unsigned char GROUND = 0;

// Every tile's walkable ground is area 0; named areas are 1 to 15. Polygons carry their area as
// a flag bit, so a filter can leave areas out.
static void set_areas(rcPolyMesh& pm) {
    for (int i = 0; i < pm.npolys; ++i) {
        if (pm.areas[i] == RC_WALKABLE_AREA) pm.areas[i] = GROUND;
        pm.flags[i] = (unsigned short)(1u << (pm.areas[i] & 15));
    }
}

static void apply_filter(dtQueryFilter& f, const Z3dNavFilter* filter) {
    if (!filter) return;
    for (int i = 0; i < 16; ++i) f.setAreaCost(i, filter->costs[i]);
    f.setIncludeFlags(filter->include);
    f.setExcludeFlags(0);
}

extern "C" {

// Builds one tile. Returns 1 with the tile's data (free it with z3d_nav_free unless it's given to
// a navmesh), 0 when the tile has nothing to walk on, -1 when building failed.
int z3d_nav_build_tile(const Z3dNavConfig* c, const float* verts, int nverts, const int* tris, int ntris,
                       const Z3dNavAreaBox* boxes, int nboxes, const Z3dNavLink* links, int nlinks,
                       unsigned char** out_data, int* out_size) {
    *out_data = nullptr;
    *out_size = 0;
    rcContext ctx(false);
    rcConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.cs = c->cell_size;
    cfg.ch = c->cell_height;
    cfg.walkableSlopeAngle = c->agent_slope;
    cfg.walkableHeight = (int)ceilf(c->agent_height / cfg.ch);
    cfg.walkableClimb = (int)floorf(c->agent_climb / cfg.ch);
    cfg.walkableRadius = (int)ceilf(c->agent_radius / cfg.cs);
    cfg.maxEdgeLen = (int)(12.0f / cfg.cs);
    cfg.maxSimplificationError = 1.3f;
    cfg.minRegionArea = 8 * 8;
    cfg.mergeRegionArea = 20 * 20;
    cfg.maxVertsPerPoly = 6;
    cfg.tileSize = c->tile_cells;
    cfg.borderSize = cfg.walkableRadius + 3;
    cfg.width = cfg.tileSize + cfg.borderSize * 2;
    cfg.height = cfg.tileSize + cfg.borderSize * 2;
    cfg.detailSampleDist = cfg.cs * 6.0f;
    cfg.detailSampleMaxError = cfg.ch * 1.0f;
    rcVcopy(cfg.bmin, c->bmin);
    rcVcopy(cfg.bmax, c->bmax);
    cfg.bmin[0] -= cfg.borderSize * cfg.cs;
    cfg.bmin[2] -= cfg.borderSize * cfg.cs;
    cfg.bmax[0] += cfg.borderSize * cfg.cs;
    cfg.bmax[2] += cfg.borderSize * cfg.cs;

    int result = -1;
    rcHeightfield* hf = rcAllocHeightfield();
    rcCompactHeightfield* chf = nullptr;
    rcContourSet* cset = nullptr;
    rcPolyMesh* pmesh = nullptr;
    rcPolyMeshDetail* dmesh = nullptr;
    unsigned char* triareas = nullptr;
    do {
        if (!hf || !rcCreateHeightfield(&ctx, *hf, cfg.width, cfg.height, cfg.bmin, cfg.bmax, cfg.cs, cfg.ch)) break;
        triareas = new (std::nothrow) unsigned char[ntris > 0 ? ntris : 1];
        if (!triareas) break;
        memset(triareas, 0, ntris > 0 ? ntris : 1);
        if (ntris > 0) {
            rcMarkWalkableTriangles(&ctx, cfg.walkableSlopeAngle, verts, nverts, tris, ntris, triareas);
            if (!rcRasterizeTriangles(&ctx, verts, nverts, tris, triareas, ntris, *hf, cfg.walkableClimb)) break;
        }
        rcFilterLowHangingWalkableObstacles(&ctx, cfg.walkableClimb, *hf);
        rcFilterLedgeSpans(&ctx, cfg.walkableHeight, cfg.walkableClimb, *hf);
        rcFilterWalkableLowHeightSpans(&ctx, cfg.walkableHeight, *hf);
        chf = rcAllocCompactHeightfield();
        if (!chf || !rcBuildCompactHeightfield(&ctx, cfg.walkableHeight, cfg.walkableClimb, *hf, *chf)) break;
        if (!rcErodeWalkableArea(&ctx, cfg.walkableRadius, *chf)) break;
        for (int i = 0; i < nboxes; ++i) {
            const Z3dNavAreaBox& b = boxes[i];
            // The box's footprint, grown by the agent's radius when it cuts a hole.
            float grow = b.area == 0 ? c->agent_radius : 0.0f;
            float v[12] = {b.bmin[0] - grow, 0, b.bmin[2] - grow, b.bmax[0] + grow, 0, b.bmin[2] - grow,
                           b.bmax[0] + grow, 0, b.bmax[2] + grow, b.bmin[0] - grow, 0, b.bmax[2] + grow};
            unsigned char area = b.area == 0 ? RC_NULL_AREA : b.area;
            rcMarkConvexPolyArea(&ctx, v, 4, b.bmin[1] - c->agent_height, b.bmax[1], area, *chf);
        }
        if (!rcBuildDistanceField(&ctx, *chf)) break;
        if (!rcBuildRegions(&ctx, *chf, cfg.borderSize, cfg.minRegionArea, cfg.mergeRegionArea)) break;
        cset = rcAllocContourSet();
        if (!cset || !rcBuildContours(&ctx, *chf, cfg.maxSimplificationError, cfg.maxEdgeLen, *cset)) break;
        if (cset->nconts == 0) {
            result = 0;
            break;
        }
        pmesh = rcAllocPolyMesh();
        if (!pmesh || !rcBuildPolyMesh(&ctx, *cset, cfg.maxVertsPerPoly, *pmesh)) break;
        dmesh = rcAllocPolyMeshDetail();
        if (!dmesh || !rcBuildPolyMeshDetail(&ctx, *pmesh, *chf, cfg.detailSampleDist, cfg.detailSampleMaxError, *dmesh)) break;
        if (pmesh->npolys == 0) {
            result = 0;
            break;
        }
        if (pmesh->nverts >= 0xffff) break;
        set_areas(*pmesh);

        // Links that start in this tile.
        float* con_verts = new float[(nlinks > 0 ? nlinks : 1) * 6];
        float* con_rad = new float[nlinks > 0 ? nlinks : 1];
        unsigned short* con_flags = new unsigned short[nlinks > 0 ? nlinks : 1];
        unsigned char* con_areas = new unsigned char[nlinks > 0 ? nlinks : 1];
        unsigned char* con_dir = new unsigned char[nlinks > 0 ? nlinks : 1];
        unsigned int* con_id = new unsigned int[nlinks > 0 ? nlinks : 1];
        int ncon = 0;
        for (int i = 0; i < nlinks; ++i) {
            const Z3dNavLink& l = links[i];
            if (l.start[0] < c->bmin[0] || l.start[0] >= c->bmax[0] || l.start[2] < c->bmin[2] || l.start[2] >= c->bmax[2]) continue;
            rcVcopy(&con_verts[ncon * 6], l.start);
            rcVcopy(&con_verts[ncon * 6 + 3], l.end);
            con_rad[ncon] = l.radius;
            con_areas[ncon] = l.area & 15;
            con_flags[ncon] = (unsigned short)(1u << (l.area & 15));
            con_dir[ncon] = l.both_ways ? DT_OFFMESH_CON_BIDIR : 0;
            con_id[ncon] = l.user_id;
            ++ncon;
        }

        dtNavMeshCreateParams params;
        memset(&params, 0, sizeof(params));
        params.verts = pmesh->verts;
        params.vertCount = pmesh->nverts;
        params.polys = pmesh->polys;
        params.polyAreas = pmesh->areas;
        params.polyFlags = pmesh->flags;
        params.polyCount = pmesh->npolys;
        params.nvp = pmesh->nvp;
        params.detailMeshes = dmesh->meshes;
        params.detailVerts = dmesh->verts;
        params.detailVertsCount = dmesh->nverts;
        params.detailTris = dmesh->tris;
        params.detailTriCount = dmesh->ntris;
        params.offMeshConVerts = con_verts;
        params.offMeshConRad = con_rad;
        params.offMeshConFlags = con_flags;
        params.offMeshConAreas = con_areas;
        params.offMeshConDir = con_dir;
        params.offMeshConUserID = con_id;
        params.offMeshConCount = ncon;
        params.walkableHeight = c->agent_height;
        params.walkableRadius = c->agent_radius;
        params.walkableClimb = c->agent_climb;
        params.tileX = c->tile_x;
        params.tileY = c->tile_y;
        params.tileLayer = 0;
        rcVcopy(params.bmin, pmesh->bmin);
        rcVcopy(params.bmax, pmesh->bmax);
        params.cs = cfg.cs;
        params.ch = cfg.ch;
        params.buildBvTree = true;
        unsigned char* data = nullptr;
        int size = 0;
        bool ok = dtCreateNavMeshData(&params, &data, &size);
        delete[] con_verts;
        delete[] con_rad;
        delete[] con_flags;
        delete[] con_areas;
        delete[] con_dir;
        delete[] con_id;
        if (!ok) break;
        *out_data = data;
        *out_size = size;
        result = 1;
    } while (false);
    delete[] triareas;
    rcFreeHeightField(hf);
    rcFreeCompactHeightfield(chf);
    rcFreeContourSet(cset);
    rcFreePolyMesh(pmesh);
    rcFreePolyMeshDetail(dmesh);
    return result;
}

void z3d_nav_free(unsigned char* data) { dtFree(data); }

void* z3d_navmesh_new(const float* origin, float tile_width, float tile_height, int max_tiles) {
    int tile_bits = 1;
    while ((1 << tile_bits) < max_tiles && tile_bits < 14) ++tile_bits;
    int poly_bits = 22 - tile_bits;
    dtNavMeshParams params;
    memset(&params, 0, sizeof(params));
    rcVcopy(params.orig, origin);
    params.tileWidth = tile_width;
    params.tileHeight = tile_height;
    params.maxTiles = 1 << tile_bits;
    params.maxPolys = 1 << poly_bits;
    dtNavMesh* mesh = dtAllocNavMesh();
    if (!mesh) return nullptr;
    if (dtStatusFailed(mesh->init(&params))) {
        dtFreeNavMesh(mesh);
        return nullptr;
    }
    return mesh;
}

void z3d_navmesh_free(void* mesh) { dtFreeNavMesh((dtNavMesh*)mesh); }

// Adds a tile (the navmesh owns its data from then on). Removes the tile there first.
int z3d_navmesh_add_tile(void* m, unsigned char* data, int size, int tx, int ty) {
    dtNavMesh* mesh = (dtNavMesh*)m;
    dtTileRef old = mesh->getTileRefAt(tx, ty, 0);
    if (old) mesh->removeTile(old, nullptr, nullptr);
    if (!data) return 1;
    dtStatus status = mesh->addTile(data, size, DT_TILE_FREE_DATA, 0, nullptr);
    if (dtStatusFailed(status)) {
        dtFree(data);
        return 0;
    }
    return 1;
}

void z3d_navmesh_stats(void* m, int* tiles, int* polys) {
    const dtNavMesh* mesh = (const dtNavMesh*)m;
    *tiles = 0;
    *polys = 0;
    for (int i = 0; i < mesh->getMaxTiles(); ++i) {
        const dtMeshTile* tile = mesh->getTile(i);
        if (!tile || !tile->header) continue;
        *tiles += 1;
        *polys += tile->header->polyCount;
    }
}

// The mesh's triangles (9 floats each) and their areas, for drawing; up to max. Returns how many
// there are in all.
int z3d_navmesh_triangles(void* m, float* out, unsigned char* areas, int max) {
    const dtNavMesh* mesh = (const dtNavMesh*)m;
    int n = 0;
    for (int i = 0; i < mesh->getMaxTiles(); ++i) {
        const dtMeshTile* tile = mesh->getTile(i);
        if (!tile || !tile->header) continue;
        for (int p = 0; p < tile->header->polyCount; ++p) {
            const dtPoly* poly = &tile->polys[p];
            if (poly->getType() == DT_POLYTYPE_OFFMESH_CONNECTION) continue;
            const dtPolyDetail* pd = &tile->detailMeshes[p];
            for (int j = 0; j < pd->triCount; ++j) {
                const unsigned char* t = &tile->detailTris[(pd->triBase + j) * 4];
                if (n < max) {
                    for (int k = 0; k < 3; ++k) {
                        const float* v = t[k] < poly->vertCount ? &tile->verts[poly->verts[t[k]] * 3]
                                                                : &tile->detailVerts[(pd->vertBase + t[k] - poly->vertCount) * 3];
                        rcVcopy(&out[n * 9 + k * 3], v);
                    }
                    areas[n] = poly->getArea();
                }
                ++n;
            }
        }
    }
    return n;
}

struct Query {
    dtNavMeshQuery* q;
};

void* z3d_query_new(void* mesh, int max_nodes) {
    dtNavMeshQuery* q = dtAllocNavMeshQuery();
    if (!q) return nullptr;
    if (dtStatusFailed(q->init((dtNavMesh*)mesh, max_nodes))) {
        dtFreeNavMeshQuery(q);
        return nullptr;
    }
    return q;
}

void z3d_query_free(void* q) { dtFreeNavMeshQuery((dtNavMeshQuery*)q); }

int z3d_query_nearest(void* qq, const Z3dNavFilter* filter, const float* pos, const float* extents, float* out) {
    dtNavMeshQuery* q = (dtNavMeshQuery*)qq;
    dtQueryFilter f;
    apply_filter(f, filter);
    dtPolyRef ref = 0;
    if (dtStatusFailed(q->findNearestPoly(pos, extents, &f, &ref, out)) || !ref) return 0;
    return 1;
}

// A path's corners from start to end (or as near as it gets). Returns how many; `complete` says
// whether it reaches the end.
int z3d_query_path(void* qq, const Z3dNavFilter* filter, const float* start, const float* end, const float* extents,
                   float* out, int max_points, int* complete) {
    dtNavMeshQuery* q = (dtNavMeshQuery*)qq;
    dtQueryFilter f;
    apply_filter(f, filter);
    *complete = 0;
    dtPolyRef from = 0, to = 0;
    float a[3], b[3];
    if (dtStatusFailed(q->findNearestPoly(start, extents, &f, &from, a)) || !from) return 0;
    if (dtStatusFailed(q->findNearestPoly(end, extents, &f, &to, b)) || !to) return 0;
    static const int MAX = 512;
    dtPolyRef polys[MAX];
    int npolys = 0;
    dtStatus status = q->findPath(from, to, a, b, &f, polys, &npolys, MAX);
    if (dtStatusFailed(status) || npolys == 0) return 0;
    float end_pos[3];
    rcVcopy(end_pos, b);
    if (polys[npolys - 1] != to) {
        // Only part of the way: to the nearest point of the last polygon.
        q->closestPointOnPoly(polys[npolys - 1], b, end_pos, nullptr);
    } else if (!dtStatusDetail(status, DT_PARTIAL_RESULT)) {
        *complete = 1;
    }
    int n = 0;
    q->findStraightPath(a, end_pos, polys, npolys, out, nullptr, nullptr, &n, max_points, 0);
    return n;
}

// Walks a straight line along the mesh: `t` is how far it gets (1 or more: all the way).
int z3d_query_raycast(void* qq, const Z3dNavFilter* filter, const float* start, const float* end, const float* extents, float* t, float* normal) {
    dtNavMeshQuery* q = (dtNavMeshQuery*)qq;
    dtQueryFilter f;
    apply_filter(f, filter);
    dtPolyRef from = 0;
    float a[3];
    if (dtStatusFailed(q->findNearestPoly(start, extents, &f, &from, a)) || !from) return 0;
    dtPolyRef path[64];
    int n = 0;
    if (dtStatusFailed(q->raycast(from, a, end, &f, t, normal, path, &n, 64))) return 0;
    return 1;
}

static unsigned int g_seed = 1;
static float frand() {
    g_seed = g_seed * 1664525u + 1013904223u;
    return (float)(g_seed >> 8) / 16777216.0f;
}

int z3d_query_random_around(void* qq, const Z3dNavFilter* filter, const float* center, float radius, const float* extents, unsigned int seed, float* out) {
    dtNavMeshQuery* q = (dtNavMeshQuery*)qq;
    dtQueryFilter f;
    apply_filter(f, filter);
    dtPolyRef from = 0;
    float a[3];
    if (dtStatusFailed(q->findNearestPoly(center, extents, &f, &from, a)) || !from) return 0;
    g_seed = seed ? seed : 1;
    dtPolyRef ref = 0;
    if (dtStatusFailed(q->findRandomPointAroundCircle(from, a, radius, &f, frand, &ref, out)) || !ref) return 0;
    return 1;
}

void* z3d_crowd_new(void* mesh, int max_agents, float max_radius) {
    dtCrowd* crowd = dtAllocCrowd();
    if (!crowd) return nullptr;
    if (!crowd->init(max_agents, max_radius, (dtNavMesh*)mesh)) {
        dtFreeCrowd(crowd);
        return nullptr;
    }
    // Avoidance quality: the highest of Detour's presets.
    dtObstacleAvoidanceParams p;
    memcpy(&p, crowd->getObstacleAvoidanceParams(0), sizeof(p));
    p.velBias = 0.5f;
    p.adaptiveDivs = 7;
    p.adaptiveRings = 3;
    p.adaptiveDepth = 3;
    crowd->setObstacleAvoidanceParams(3, &p);
    return crowd;
}

void z3d_crowd_free(void* crowd) { dtFreeCrowd((dtCrowd*)crowd); }

void z3d_crowd_set_filter(void* c, const Z3dNavFilter* filter) {
    dtCrowd* crowd = (dtCrowd*)c;
    apply_filter(*crowd->getEditableFilter(0), filter);
}

static void to_params(const Z3dAgentParams* a, dtCrowdAgentParams* p) {
    memset(p, 0, sizeof(*p));
    p->radius = a->radius;
    p->height = a->height;
    p->maxAcceleration = a->max_accel;
    p->maxSpeed = a->max_speed;
    p->collisionQueryRange = a->radius * 12.0f;
    p->pathOptimizationRange = a->radius * 30.0f;
    p->updateFlags = DT_CROWD_ANTICIPATE_TURNS | DT_CROWD_OPTIMIZE_VIS | DT_CROWD_OPTIMIZE_TOPO;
    if (a->avoid) p->updateFlags |= DT_CROWD_OBSTACLE_AVOIDANCE | DT_CROWD_SEPARATION;
    p->obstacleAvoidanceType = 3;
    p->separationWeight = a->separation;
    p->queryFilterType = 0;
}

int z3d_crowd_add(void* c, const float* pos, const Z3dAgentParams* a) {
    dtCrowdAgentParams p;
    to_params(a, &p);
    return ((dtCrowd*)c)->addAgent(pos, &p);
}

void z3d_crowd_remove(void* c, int idx) { ((dtCrowd*)c)->removeAgent(idx); }

void z3d_crowd_update_params(void* c, int idx, const Z3dAgentParams* a) {
    dtCrowdAgentParams p;
    to_params(a, &p);
    ((dtCrowd*)c)->updateAgentParameters(idx, &p);
}

int z3d_crowd_target(void* c, int idx, const float* pos) {
    dtCrowd* crowd = (dtCrowd*)c;
    dtPolyRef ref = 0;
    float nearest[3];
    crowd->getNavMeshQuery()->findNearestPoly(pos, crowd->getQueryExtents(), crowd->getFilter(0), &ref, nearest);
    if (!ref) return 0;
    return crowd->requestMoveTarget(idx, ref, nearest) ? 1 : 0;
}

void z3d_crowd_stop(void* c, int idx) { ((dtCrowd*)c)->resetMoveTarget(idx); }

void z3d_crowd_update(void* c, float dt) { ((dtCrowd*)c)->update(dt, nullptr); }

int z3d_crowd_info(void* c, int idx, Z3dAgentInfo* out) {
    const dtCrowdAgent* ag = ((dtCrowd*)c)->getAgent(idx);
    if (!ag) return 0;
    rcVcopy(out->pos, ag->npos);
    rcVcopy(out->vel, ag->vel);
    rcVcopy(out->target, ag->targetPos);
    out->state = ag->state;
    out->target_state = ag->targetState;
    out->corners = ag->ncorners;
    memcpy(out->corner, ag->cornerVerts, sizeof(float) * 3 * (ag->ncorners < 4 ? ag->ncorners : 4));
    out->partial = ag->partial ? 1 : 0;
    out->active = ag->active ? 1 : 0;
    return 1;
}

// Puts an agent where its entity is (when something else moved it).
void z3d_crowd_place(void* c, int idx, const float* pos) {
    dtCrowd* crowd = (dtCrowd*)c;
    dtCrowdAgent* ag = crowd->getEditableAgent(idx);
    if (!ag || !ag->active || ag->state != DT_CROWDAGENT_STATE_WALKING) return;
    ag->corridor.movePosition(pos, const_cast<dtNavMeshQuery*>(crowd->getNavMeshQuery()), crowd->getFilter(0));
    rcVcopy(ag->npos, ag->corridor.getPos());
}

// Moves an agent straight to a place (the game moved its entity there): onto the mesh's
// nearest point, still heading where it was going.
void z3d_crowd_teleport(void* c, int idx, const float* pos) {
    dtCrowd* crowd = (dtCrowd*)c;
    dtCrowdAgent* ag = crowd->getEditableAgent(idx);
    if (!ag || !ag->active) return;
    dtPolyRef ref = 0;
    float nearest[3];
    crowd->getNavMeshQuery()->findNearestPoly(pos, crowd->getQueryExtents(), crowd->getFilter(ag->params.queryFilterType), &ref, nearest);
    if (!ref) return;
    ag->corridor.reset(ref, nearest);
    ag->boundary.reset();
    ag->partial = false;
    ag->topologyOptTime = 0;
    ag->targetReplanTime = 0;
    ag->nneis = 0;
    ag->ncorners = 0;
    rcVcopy(ag->npos, nearest);
    ag->dvel[0] = ag->dvel[1] = ag->dvel[2] = 0;
    ag->nvel[0] = ag->nvel[1] = ag->nvel[2] = 0;
    ag->vel[0] = ag->vel[1] = ag->vel[2] = 0;
    ag->state = DT_CROWDAGENT_STATE_WALKING;
    if (ag->targetState != DT_CROWDAGENT_TARGET_NONE && ag->targetRef) {
        float target[3];
        rcVcopy(target, ag->targetPos);
        crowd->requestMoveTarget(idx, ag->targetRef, target);
    }
}

}  // extern "C"
