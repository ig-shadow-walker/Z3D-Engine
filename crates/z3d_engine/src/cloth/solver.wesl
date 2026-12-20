// z3d's cloth solver on the GPU: the passes of `Solver::run` in cloth/solver.rs (Jolt's cloth
// update, written again), one entry point for each. Both engines run this file as it is:
// Z3D's through wgpu, the three.js runtime through WebGPU. It uses nothing beyond plain WGSL
// so both read it unchanged.
//
// A step is: `begin` (only when the cloth jumps, is carried or stops), `air`, then for each
// small step `integrate`, `fold` once for each colour, `joint`, `edge` once for each
// colour, and `finish`. `stage` says which colour or small step a pass is. A cloth that
// keeps off itself (`self_distance` above 0) runs `grid_clear`, `grid_fill` and `grid_find`
// after `air`, and ends each small step with `repel` and `repel_apply`.
//
// What changes in solver.rs changes here, and the other way round.

struct Params {
    // Every particle moves by this first (rows of a 3 × 4 matrix), and free ones by `carry`.
    all_x: vec4f,
    all_y: vec4f,
    all_z: vec4f,
    carry: vec3f,
    // Seconds of a small step, and of the whole step.
    dt: f32,
    gravity: vec3f,
    step_dt: f32,
    // What positions are kept against, in the world.
    origin: vec3f,
    damping: f32,
    wearer: vec3f,
    settle: f32,
    wind_direction: vec3f,
    wind_speed: f32,
    wind_gusts: f32,
    wind_gust_seconds: f32,
    wind_turbulence: f32,
    wind_drift: f32,
    time: f32,
    drag: f32,
    lift: f32,
    friction: f32,
    thickness: f32,
    max_speed: f32,
    back_stop_radius: f32,
    // 1: every particle stops in `begin`.
    stop: u32,
    particles: u32,
    colliders: u32,
    joints: u32,
    // Where the lists in `topology` start: each particle's first face, the faces at
    // particles, and each face's three particles. (Tethers are at 0.)
    face_start: u32,
    face_list: u32,
    faces: u32,
    // The cells in `grid` (a power of two), and the metres the cloth's particles keep from
    // each other (0: it passes through itself).
    cells: u32,
    self_distance: f32,
}

// One pass: its range in `edges` or `folds`, how far through the step it is (for `joints`),
// and whether it is the step's first small step (1) or last (2).
struct Stage {
    start: u32,
    count: u32,
    along: f32,
    flags: u32,
}

// Where a particle's joints put it.
struct Joint {
    before: vec3f,
    particle: u32,
    now: vec3f,
    max_distance: f32,
    normal: vec3f,
    back_stop: f32,
    // How fast it is drawn back there, per second (0: not at all).
    drive: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

struct Edge {
    a: u32,
    b: u32,
    rest: f32,
    compliance: f32,
}

struct Fold {
    v: vec4u,
    angle: f32,
    compliance: f32,
    pad: vec2f,
}

// A shape: 0 a sphere (size.x its radius), 1 a capsule along its Y (size.x its radius,
// size.y half its length), 2 a box (size half its sides).
struct Collider {
    turn: vec4f,
    place: vec3f,
    kind: u32,
    size: vec3f,
    pad: f32,
}

struct Colliders {
    list: array<Collider, 64>,
}

const NONE: u32 = 0xffffffffu;
// Distances from here up have no limit.
const FREE: f32 = 1.0e37;
const FIRST: u32 = 1u;
const LAST: u32 = 2u;
const SETTLE_SPEED: f32 = 0.5;
const AIR: f32 = 1.2;
const PI: f32 = 3.14159265;
// Particles looked at in one cell of the grid.
const CELL_MOST: u32 = 64u;
// Particles listed as near one for a step.
const NEAR_MOST: u32 = 24u;
// How far around a particle others are listed for a step, in the distances the cloth keeps
// off itself by.
const NEAR_REACH: f32 = 1.5;

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<uniform> stage: Stage;
// Six lists, each `particles` long: places (w: 1 / mass, 0 held), places before the small
// step, velocities, collider planes, the air's push, and places at rest. (`repel` leaves
// what it works out in the second and the fifth: nothing else needs them by then.)
@group(0) @binding(2) var<storage, read_write> state: array<vec4f>;
@group(0) @binding(3) var<storage, read> joints: array<Joint>;
@group(0) @binding(4) var<storage, read> edges: array<Edge>;
@group(0) @binding(5) var<storage, read> folds: array<Fold>;
@group(0) @binding(6) var<storage, read> topology: array<u32>;
@group(0) @binding(7) var<uniform> colliders: Colliders;
// What a cloth keeps off itself by: the first particle in each of `cells` cells, for each
// particle the next one in its cell, then for each particle the `NEAR_MOST` near it for
// this step (`NONE` ends a list).
@group(0) @binding(8) var<storage, read_write> grid: array<atomic<u32>>;

fn turned(q: vec4f, v: vec3f) -> vec3f {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn or_zero(v: vec3f) -> vec3f {
    let length_sq = dot(v, v);
    if length_sq > 0.0 {
        return v / sqrt(length_sq);
    }
    return vec3f(0.0);
}

// The wind at a place in the world (`Wind::at` in cloth/wind.rs).
fn wind_at(place: vec3f, time: f32) -> vec3f {
    let q = place * 0.35 + vec3f(time * 0.9, time * 0.7, time * 1.1);
    let swirl = vec3f(sin(q.y * 1.7 + q.z * 1.3), sin(q.z * 1.9 + q.x * 1.1), sin(q.x * 1.5 + q.y * 2.3));
    if params.wind_speed <= 0.0 {
        return swirl * params.wind_drift;
    }
    let seconds = max(params.wind_gust_seconds, 0.1);
    let phase = time / seconds - dot(place, params.wind_direction) / (max(params.wind_speed, 0.1) * seconds);
    let tau = 2.0 * PI;
    let gust = sin(tau * phase) * 0.6 + sin(tau * phase * 2.31 + 1.7) * 0.4;
    let speed = params.wind_speed * (1.0 + params.wind_gusts * gust);
    return params.wind_direction * speed + swirl * (params.wind_turbulence * params.wind_speed + params.wind_drift);
}

// The air's push on one corner (of `weight`, 1 / its mass) of a triangle (`FacePush` in
// cloth/wind.rs).
fn face_push(a: vec3f, b: vec3f, c: vec3f, own: vec3f, weight: f32) -> vec3f {
    let across_face = cross(b - a, c - a);
    let double_area = length(across_face);
    if double_area < 1.0e-12 {
        return vec3f(0.0);
    }
    var normal = across_face / double_area;
    let air = wind_at((a + b + c) / 3.0, params.time) - own;
    let speed = length(air);
    if speed < 1.0e-4 {
        return vec3f(0.0);
    }
    let along = air / speed;
    var facing = dot(normal, along);
    if facing < 0.0 {
        normal = -normal;
        facing = -facing;
    }
    let pressure = 0.5 * AIR * (double_area * 0.5) * speed * speed;
    let across = or_zero(normal - along * facing);
    let leaning = sqrt(max(1.0 - facing * facing, 0.0));
    let change = params.step_dt * weight / 3.0;
    return along * min(pressure * params.drag * facing * change, speed * 0.9) + across * min(pressure * params.lift * facing * leaning * change, speed * 0.5);
}

// Jumps, the origin moving, and being carried along.
@compute @workgroup_size(64)
fn begin(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    let q = vec4f(p.xyz, 1.0);
    var place = vec3f(dot(params.all_x, q), dot(params.all_y, q), dot(params.all_z, q));
    if p.w > 0.0 {
        place += params.carry;
    }
    state[i] = vec4f(place, p.w);
    if params.stop != 0u {
        state[2u * n + i] = vec4f(0.0);
    }
}

// Each free particle's plane (that of the collider it is deepest in, or nearest to) and the
// air's push on it.
@compute @workgroup_size(64)
fn air(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    var plane = vec4f(0.0);
    var push = vec3f(0.0);
    if p.w > 0.0 {
        var deepest = -3.0e38;
        for (var c = 0u; c < params.colliders; c++) {
            let collider = colliders.list[c];
            let back = vec4f(-collider.turn.xyz, collider.turn.w);
            let local = turned(back, p.xyz - collider.place);
            var depth = 0.0;
            var point = vec3f(0.0);
            var normal = vec3f(0.0, 1.0, 0.0);
            if collider.kind == 0u {
                let radius = collider.size.x;
                let dist = length(local);
                if dist > 0.0 {
                    normal = local / dist;
                }
                depth = radius - dist;
                point = normal * radius;
            } else if collider.kind == 1u {
                let radius = collider.size.x;
                let half_length = collider.size.y;
                if abs(local.y) <= half_length {
                    let flat = vec3f(local.x, 0.0, local.z);
                    let dist = length(flat);
                    normal = vec3f(1.0, 0.0, 0.0);
                    if dist > 0.0 {
                        normal = flat / dist;
                    }
                    depth = radius - dist;
                    point = normal * radius;
                } else {
                    var centre = vec3f(0.0, half_length, 0.0);
                    if local.y < 0.0 {
                        centre.y = -half_length;
                    }
                    let delta = local - centre;
                    let dist = length(delta);
                    normal = delta / dist;
                    depth = radius - dist;
                    point = centre + normal * radius;
                }
            } else {
                let half = collider.size;
                let clamped = clamp(local, -half, half);
                if all(clamped == local) {
                    let delta = half - abs(local);
                    let facing = sign(local) + (vec3f(1.0) - abs(sign(local)));
                    if delta.x <= delta.y && delta.x <= delta.z {
                        normal = vec3f(facing.x, 0.0, 0.0);
                        depth = delta.x;
                    } else if delta.y <= delta.z {
                        normal = vec3f(0.0, facing.y, 0.0);
                        depth = delta.y;
                    } else {
                        normal = vec3f(0.0, 0.0, facing.z);
                        depth = delta.z;
                    }
                    point = normal * half;
                } else {
                    let out = local - clamped;
                    let dist = length(out);
                    normal = out / dist;
                    depth = -dist;
                    point = clamped;
                }
            }
            if depth > deepest {
                deepest = depth;
                let world_normal = turned(collider.turn, normal);
                let world_point = collider.place + turned(collider.turn, point);
                // (`rest.w`: how far inside its colliders it may be.)
                plane = vec4f(world_normal, -dot(world_normal, world_point) + state[5u * n + i].w);
            }
        }
        if params.drag > 0.0 || params.lift > 0.0 {
            let first = topology[params.face_start + i];
            let end = topology[params.face_start + i + 1u];
            for (var k = first; k < end; k++) {
                let face = params.faces + 3u * topology[params.face_list + k];
                let ia = topology[face];
                let ib = topology[face + 1u];
                let ic = topology[face + 2u];
                let own = (state[2u * n + ia].xyz + state[2u * n + ib].xyz + state[2u * n + ic].xyz) / 3.0;
                push += face_push(state[ia].xyz + params.origin, state[ib].xyz + params.origin, state[ic].xyz + params.origin, own, p.w);
            }
        }
    }
    state[3u * n + i] = plane;
    state[4u * n + i] = vec4f(push, 0.0);
}

// Moves each particle by its velocity. The step's first also takes the air's push and the
// cloth's own friction.
@compute @workgroup_size(64)
fn integrate(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    var velocity = state[2u * n + i].xyz;
    if p.w > 0.0 {
        if (stage.flags & FIRST) != 0u {
            velocity += state[4u * n + i].xyz;
            if params.settle > 0.0 {
                let against = velocity - params.wearer;
                let speed = length(against);
                if speed < SETTLE_SPEED {
                    let keep = max(1.0 - params.settle * params.step_dt * (1.0 - speed / SETTLE_SPEED), 0.0);
                    velocity = params.wearer + against * keep;
                }
            }
        }
        velocity = (velocity + params.gravity * params.dt) * max(1.0 - params.damping * params.dt, 0.0);
    }
    state[n + i] = vec4f(p.xyz, 0.0);
    state[i] = vec4f(p.xyz + velocity * params.dt, p.w);
    state[2u * n + i] = vec4f(velocity, 0.0);
}

// Keeps the angle between two triangles.
@compute @workgroup_size(64)
fn fold(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= stage.count {
        return;
    }
    let f = folds[stage.start + id.x];
    let p0 = state[f.v.x];
    let p1 = state[f.v.y];
    let p2 = state[f.v.z];
    let p3 = state[f.v.w];
    let x0 = p0.xyz;
    let x1 = p1.xyz;
    let x2 = p2.xyz;
    let x3 = p3.xyz;
    let e = x1 - x0;
    let e_len = length(e);
    if e_len < 1.0e-6 {
        return;
    }
    let x1x2 = x2 - x1;
    let x1x3 = x3 - x1;
    var n1 = cross(x2 - x0, x1x2);
    var n2 = cross(x1x3, x3 - x0);
    let n1_sq = dot(n1, n1);
    let n2_sq = dot(n2, n2);
    if n1_sq * n2_sq < 1.0e-24 {
        return;
    }
    var side = 1.0;
    if dot(cross(n2, n1), e) < 0.0 {
        side = -1.0;
    }
    let d = clamp(dot(n1, n2) / sqrt(n1_sq * n2_sq), -1.0, 1.0);
    var c = side * acos(d) - f.angle;
    if c > PI {
        c -= 2.0 * PI;
    } else if c < -PI {
        c += 2.0 * PI;
    }
    n1 /= n1_sq;
    n2 /= n2_sq;
    let d0 = (n1 * dot(x1x2, e) + n2 * dot(x1x3, e)) / e_len;
    let d2 = n1 * e_len;
    let d3 = n2 * e_len;
    let d1 = -d0 - d2 - d3;
    let denom = p0.w * dot(d0, d0) + p1.w * dot(d1, d1) + p2.w * dot(d2, d2) + p3.w * dot(d3, d3) + f.compliance / (params.dt * params.dt);
    if denom < 1.0e-12 {
        return;
    }
    let lambda = c / denom;
    if p0.w > 0.0 {
        state[f.v.x] = vec4f(x0 - d0 * (lambda * p0.w), p0.w);
    }
    if p1.w > 0.0 {
        state[f.v.y] = vec4f(x1 - d1 * (lambda * p1.w), p1.w);
    }
    if p2.w > 0.0 {
        state[f.v.z] = vec4f(x2 - d2 * (lambda * p2.w), p2.w);
    }
    if p3.w > 0.0 {
        state[f.v.w] = vec4f(x3 - d3 * (lambda * p3.w), p3.w);
    }
}

// Keeps particles by where their joints put them: those go from where they were to where
// they are over the step.
@compute @workgroup_size(64)
fn joint(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= params.joints {
        return;
    }
    let t = joints[id.x];
    let p = state[t.particle];
    var place = p.xyz;
    let skin = t.before * (1.0 - stage.along) + t.now * stage.along;
    if t.max_distance <= 0.0 {
        place = skin;
    } else {
        if t.drive > 0.0 {
            place = mix(place, skin, 1.0 - exp(-t.drive * params.dt));
        }
        if t.back_stop < t.max_distance {
            let centre = skin - t.normal * (t.back_stop + params.back_stop_radius);
            let delta = place - centre;
            let dist_sq = dot(delta, delta);
            if dist_sq < params.back_stop_radius * params.back_stop_radius {
                let dist = sqrt(dist_sq);
                if dist > 0.0 {
                    place = centre + delta * (params.back_stop_radius / dist);
                } else {
                    place = centre + t.normal * params.back_stop_radius;
                }
            }
        }
        if t.max_distance < FREE {
            let delta = place - skin;
            let dist_sq = dot(delta, delta);
            let most = t.max_distance * t.max_distance;
            if dist_sq > most {
                place = skin + delta * sqrt(most / dist_sq);
            }
        }
    }
    state[t.particle] = vec4f(place, p.w);
}

// Keeps two particles a length apart.
@compute @workgroup_size(64)
fn edge(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= stage.count {
        return;
    }
    let e = edges[stage.start + id.x];
    let p0 = state[e.a];
    let p1 = state[e.b];
    let delta = p1.xyz - p0.xyz;
    let dist = length(delta);
    let denom = dist * (p0.w + p1.w + e.compliance / (params.dt * params.dt));
    if denom < 1.0e-12 {
        return;
    }
    let correction = delta * ((dist - e.rest) / denom);
    if p0.w > 0.0 {
        state[e.a] = vec4f(p0.xyz + correction * p0.w, p0.w);
    }
    if p1.w > 0.0 {
        state[e.b] = vec4f(p1.xyz - correction * p1.w, p1.w);
    }
}

// Tethers, each free particle's new velocity, and its collider's plane.
@compute @workgroup_size(64)
fn finish(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    if p.w <= 0.0 {
        return;
    }
    var place = p.xyz;
    let anchor = topology[2u * i];
    if anchor != NONE {
        let most = bitcast<f32>(topology[2u * i + 1u]);
        let held = state[anchor].xyz;
        let delta = place - held;
        let dist_sq = dot(delta, delta);
        if dist_sq > most * most {
            place = held + delta * (most / sqrt(dist_sq));
        }
    }
    var velocity = (place - state[n + i].xyz) / params.dt;
    let plane = state[3u * n + i];
    if dot(plane.xyz, plane.xyz) > 0.5 {
        let depth = -(dot(plane.xyz, place) + plane.w) + params.thickness;
        if depth > 0.0 {
            // Out of the shape. The velocity is already taken, so this adds none.
            place += plane.xyz * depth;
            let across = plane.xyz * dot(plane.xyz, velocity);
            let along = velocity - across;
            let speed = length(along);
            if speed > 0.0 {
                velocity -= along * min(params.friction * depth / (speed * params.dt), 1.0);
            }
            velocity -= across;
        }
    }
    if (stage.flags & LAST) != 0u {
        let speed_sq = dot(velocity, velocity);
        let most = params.max_speed * params.max_speed;
        if speed_sq > most {
            velocity *= sqrt(most / speed_sq);
        }
    }
    state[i] = vec4f(place, p.w);
    state[2u * n + i] = vec4f(velocity, 0.0);
}

// The cell a place is in.
fn cell_of(place: vec3f) -> vec3i {
    return vec3i(floor(place / (params.self_distance * NEAR_REACH)));
}

// Where a cell is in the grid.
fn slot_of(cell: vec3i) -> u32 {
    let c = bitcast<vec3u>(cell);
    return ((c.x * 73856093u) ^ (c.y * 19349663u) ^ (c.z * 83492791u)) & (params.cells - 1u);
}

// Empties the grid.
@compute @workgroup_size(64)
fn grid_clear(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= params.cells {
        return;
    }
    atomicStore(&grid[id.x], NONE);
}

// Puts each particle in its cell: it becomes the cell's first, and what was is its next.
@compute @workgroup_size(64)
fn grid_fill(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= params.particles {
        return;
    }
    let next = atomicExchange(&grid[slot_of(cell_of(state[i].xyz))], i);
    atomicStore(&grid[params.cells + i], next);
}

// Lists the particles near each free one for the step: those within `NEAR_REACH` times
// `self_distance` of it now that aren't nearer than `self_distance` at rest.
@compute @workgroup_size(64)
fn grid_find(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let list = params.cells + n + i * NEAR_MOST;
    let p = state[i];
    var found = 0u;
    if p.w > 0.0 {
        let own = cell_of(p.xyz);
        let rest = state[5u * n + i].xyz;
        let reach = params.self_distance * NEAR_REACH;
        for (var dz = -1; dz <= 1 && found < NEAR_MOST; dz++) {
            for (var dy = -1; dy <= 1 && found < NEAR_MOST; dy++) {
                for (var dx = -1; dx <= 1 && found < NEAR_MOST; dx++) {
                    let cell = own + vec3i(dx, dy, dz);
                    var other = atomicLoad(&grid[slot_of(cell)]);
                    for (var seen = 0u; seen < CELL_MOST && other != NONE && found < NEAR_MOST; seen++) {
                        let j = other;
                        other = atomicLoad(&grid[params.cells + j]);
                        let q = state[j].xyz;
                        // Other cells land in the same place in the grid: only the
                        // particles really in this one count, so none counts twice.
                        if j == i || any(cell_of(q) != cell) {
                            continue;
                        }
                        let delta = p.xyz - q;
                        let at_rest = rest - state[5u * n + j].xyz;
                        if dot(delta, delta) >= reach * reach || dot(at_rest, at_rest) < params.self_distance * params.self_distance {
                            continue;
                        }
                        atomicStore(&grid[list + found], j);
                        found++;
                    }
                }
            }
        }
    }
    if found < NEAR_MOST {
        atomicStore(&grid[list + found], NONE);
    }
}

// Keeps the cloth off itself, after a small step's velocities are taken: what each free
// particle moves by, away from those listed near it that are nearer than `self_distance`,
// the average of what each asks of it, and the speed it loses towards them (and, by the
// cloth's friction, across them).
@compute @workgroup_size(64)
fn repel(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    var push = vec3f(0.0);
    var slow = vec3f(0.0);
    var pushes = 0u;
    if p.w > 0.0 {
        let velocity = state[2u * n + i].xyz;
        let list = params.cells + n + i * NEAR_MOST;
        for (var k = 0u; k < NEAR_MOST; k++) {
            let j = atomicLoad(&grid[list + k]);
            if j == NONE {
                break;
            }
            let q = state[j];
            let delta = p.xyz - q.xyz;
            let now_sq = dot(delta, delta);
            if now_sq >= params.self_distance * params.self_distance || now_sq < 1.0e-12 {
                continue;
            }
            let now = sqrt(now_sq);
            let away = delta / now;
            let share = p.w / (p.w + q.w);
            let depth = params.self_distance - now;
            push += away * (depth * share);
            let against = velocity - state[2u * n + j].xyz;
            let towards = dot(against, away);
            let across = against - away * towards;
            let speed = length(across);
            if speed > 0.0 {
                slow -= across * (share * min(params.friction * depth / (speed * params.dt), 1.0));
            }
            if towards < 0.0 {
                slow -= away * (towards * share);
            }
            pushes += 1u;
        }
    }
    if pushes > 0u {
        push /= f32(pushes);
        slow /= f32(pushes);
    }
    state[n + i] = vec4f(push, 0.0);
    state[4u * n + i] = vec4f(slow, 0.0);
}

// Moves each particle by what `repel` worked out, once all of them have gone by where the
// others were.
@compute @workgroup_size(64)
fn repel_apply(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let n = params.particles;
    if i >= n {
        return;
    }
    let p = state[i];
    state[i] = vec4f(p.xyz + state[n + i].xyz, p.w);
    state[2u * n + i] = vec4f(state[2u * n + i].xyz + state[4u * n + i].xyz, 0.0);
}
