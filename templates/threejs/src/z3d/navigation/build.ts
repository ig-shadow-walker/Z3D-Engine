// z3d's runtime for three.js games: building one navmesh tile with Recast (recast-navigation's
// WebAssembly build), the same steps and settings as Z3D's engine: the triangles under the
// tile rasterised, ledges and low ceilings filtered out, the floor eroded by the agent's
// radius, area boxes marked (holes grown by the radius), then regions, contours, polygons and
// the detail mesh, with the links that start in the tile. Walkable ground is area 0; named
// areas are 1 to 14; each polygon's flag is the bit of its area, so a filter can leave areas
// out.

import {
  Detour,
  NavMeshCreateParams,
  Recast,
  RecastBuildContext,
  TriangleAreasArray,
  TrianglesArray,
  VerticesArray,
  allocCompactHeightfield,
  allocContourSet,
  allocHeightfield,
  allocPolyMesh,
  allocPolyMeshDetail,
  buildCompactHeightfield,
  buildContours,
  buildDistanceField,
  buildPolyMesh,
  buildPolyMeshDetail,
  buildRegions,
  createHeightfield,
  createNavMeshData,
  erodeWalkableArea,
  filterLedgeSpans,
  filterLowHangingWalkableObstacles,
  filterWalkableLowHeightSpans,
  freeCompactHeightfield,
  freeContourSet,
  freeHeightfield,
  freePolyMesh,
  freePolyMeshDetail,
  markConvexPolyArea,
  markWalkableTriangles,
  rasterizeTriangles,
  statusFailed,
  type NavMesh,
  type OffMeshConnectionParams,
  type RecastCompactHeightfield,
  type RecastContourSet,
  type RecastHeightfield,
  type RecastPolyMesh,
  type RecastPolyMeshDetail,
} from "@recast-navigation/core";
import type { AgentKind, Vec3 } from "./config";

/** A box that marks an area (`area` 1 and up) or cuts a hole (`area` 0), in Recast's space. */
export interface AreaBox {
  min: Vec3;
  max: Vec3;
  area: number;
}

/** A link from one place to another the mesh doesn't join (Recast's space). */
export interface Link {
  start: Vec3;
  end: Vec3;
  radius: number;
  bothWays: boolean;
  area: number;
}

export interface TileSpec {
  x: number;
  y: number;
  /** The tile's own bounds (without the border Recast builds around it). */
  min: Vec3;
  max: Vec3;
  cell: number;
  cellHeight: number;
  cells: number;
  kind: AgentKind;
}

/**
 * Builds a tile from `verts` (x, y, z per vertex) and `tris` (three vertex indices each).
 * Adds it to `mesh` in place of what was there. Returns its polygon count (0: nothing to walk on).
 */
export function buildTile(mesh: NavMesh, spec: TileSpec, verts: Float32Array, tris: Int32Array, boxes: AreaBox[], links: Link[]): number {
  const old = mesh.getTileRefAt(spec.x, spec.y, 0);
  if (old) mesh.removeTile(old);
  const cs = spec.cell;
  const ch = spec.cellHeight;
  const k = spec.kind;
  const walkableHeight = Math.ceil(k.height / ch);
  const walkableClimb = Math.floor(k.climb / ch);
  const walkableRadius = Math.ceil(k.radius / cs);
  const maxEdgeLen = Math.floor(12 / cs);
  const border = walkableRadius + 3;
  const size = spec.cells + border * 2;
  const bmin: Vec3 = [spec.min[0] - border * cs, spec.min[1], spec.min[2] - border * cs];
  const bmax: Vec3 = [spec.max[0] + border * cs, spec.max[1], spec.max[2] + border * cs];

  const ctx = new RecastBuildContext(false);
  let hf: RecastHeightfield | undefined;
  let chf: RecastCompactHeightfield | undefined;
  let cset: RecastContourSet | undefined;
  let pmesh: RecastPolyMesh | undefined;
  let dmesh: RecastPolyMeshDetail | undefined;
  const vArray = new VerticesArray();
  const tArray = new TrianglesArray();
  const aArray = new TriangleAreasArray();
  try {
    hf = allocHeightfield();
    if (!createHeightfield(ctx, hf, size, size, bmin, bmax, cs, ch)) throw new Error("couldn't make the tile's heightfield");
    const ntris = tris.length / 3;
    if (ntris > 0) {
      vArray.copy(verts);
      tArray.copy(tris);
      aArray.resize(ntris);
      markWalkableTriangles(ctx, k.slope, vArray, verts.length / 3, tArray, ntris, aArray);
      if (!rasterizeTriangles(ctx, vArray, verts.length / 3, tArray, aArray, ntris, hf, walkableClimb)) throw new Error("couldn't rasterise the tile's triangles");
    }
    filterLowHangingWalkableObstacles(ctx, walkableClimb, hf);
    filterLedgeSpans(ctx, walkableHeight, walkableClimb, hf);
    filterWalkableLowHeightSpans(ctx, walkableHeight, hf);
    chf = allocCompactHeightfield();
    if (!buildCompactHeightfield(ctx, walkableHeight, walkableClimb, hf, chf)) throw new Error("couldn't compact the tile's heightfield");
    if (!erodeWalkableArea(ctx, walkableRadius, chf)) throw new Error("couldn't erode the tile");
    for (const b of boxes) {
      // The box's footprint, grown by the agent's radius when it cuts a hole.
      const grow = b.area === 0 ? k.radius : 0;
      const poly = new VerticesArray();
      poly.copy([b.min[0] - grow, 0, b.min[2] - grow, b.max[0] + grow, 0, b.min[2] - grow, b.max[0] + grow, 0, b.max[2] + grow, b.min[0] - grow, 0, b.max[2] + grow]);
      markConvexPolyArea(ctx, poly, 4, b.min[1] - k.height, b.max[1], b.area === 0 ? Recast.RC_NULL_AREA : b.area, chf);
      poly.destroy();
    }
    if (!buildDistanceField(ctx, chf)) throw new Error("couldn't build the tile's distance field");
    if (!buildRegions(ctx, chf, border, 8 * 8, 20 * 20)) throw new Error("couldn't build the tile's regions");
    cset = allocContourSet();
    if (!buildContours(ctx, chf, 1.3, maxEdgeLen, cset, Recast.RC_CONTOUR_TESS_WALL_EDGES)) throw new Error("couldn't trace the tile's contours");
    if (cset.nconts() === 0) return 0;
    pmesh = allocPolyMesh();
    if (!buildPolyMesh(ctx, cset, 6, pmesh)) throw new Error("couldn't build the tile's polygons");
    dmesh = allocPolyMeshDetail();
    if (!buildPolyMeshDetail(ctx, pmesh, chf, cs * 6, ch, dmesh)) throw new Error("couldn't build the tile's detail mesh");
    const polys = pmesh.npolys();
    if (polys === 0) return 0;
    if (pmesh.nverts() >= 0xffff) throw new Error("the tile has too many vertices: make `tile` smaller");
    for (let i = 0; i < pmesh.npolys(); i++) {
      if (pmesh.areas(i) === Recast.RC_WALKABLE_AREA) pmesh.setAreas(i, 0);
      pmesh.setFlags(i, 1 << (pmesh.areas(i) & 15));
    }
    const params = new NavMeshCreateParams();
    params.setPolyMeshCreateParams(pmesh);
    params.setPolyMeshDetailCreateParams(dmesh);
    // Links that start in this tile.
    const here = links.filter((l) => l.start[0] >= spec.min[0] && l.start[0] < spec.max[0] && l.start[2] >= spec.min[2] && l.start[2] < spec.max[2]);
    if (here.length > 0) {
      params.setOffMeshConnections(
        here.map(
          (l): OffMeshConnectionParams => ({
            startPosition: { x: l.start[0], y: l.start[1], z: l.start[2] },
            endPosition: { x: l.end[0], y: l.end[1], z: l.end[2] },
            radius: l.radius,
            bidirectional: l.bothWays,
            area: l.area & 15,
            flags: 1 << (l.area & 15),
          }),
        ),
      );
    }
    params.setWalkableHeight(k.height);
    params.setWalkableRadius(k.radius);
    params.setWalkableClimb(k.climb);
    params.setCellSize(cs);
    params.setCellHeight(ch);
    params.setBuildBvTree(true);
    params.setTileX(spec.x);
    params.setTileY(spec.y);
    const created = createNavMeshData(params);
    params.destroy();
    if (!created.success) throw new Error("couldn't make the tile's navmesh data");
    const added = mesh.addTile(created.navMeshData, Detour.DT_TILE_FREE_DATA, 0);
    if (statusFailed(added.status)) throw new Error("couldn't add the tile to the navmesh");
    return polys;
  } finally {
    vArray.destroy();
    tArray.destroy();
    aArray.destroy();
    if (hf) freeHeightfield(hf);
    if (chf) freeCompactHeightfield(chf);
    if (cset) freeContourSet(cset);
    if (pmesh) freePolyMesh(pmesh);
    if (dmesh) freePolyMeshDetail(dmesh);
    ctx.destroy();
  }
}
